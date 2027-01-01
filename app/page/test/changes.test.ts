import type * as Servo from "servo-protocol";
import { execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { Changes, type Shown, changedBy, shownOf } from "../src/model/changes";
import type { Conversation } from "../src/model/conversation";
import { Diff, type Line, blockAt, cutOf, excerptOf, languageOf, reach, wordAt } from "../src/model/diff";
import { firstOf, treeOf } from "../src/model/tree";
import { type Asks, outcomeOf, pointBefore, pointsOf } from "../src/model/undo";
import { type Reply, SERVO, World, linesOf, until } from "./world";

const line = (side: Servo.LineSide, text: string): Servo.HunkLine => ({ side, text });
const HUNKS: Servo.Hunk[] = [
  {
    before: 4, after: 4, under: "fn one()",
    lines: [line("both", "a"), line("before", "b"), line("before", "c"), line("after", "B"), line("both", ""), line("both", "d")],
  },
  { before: 20, after: 19, lines: [line("both", "x"), line("after", "y")] },
];
const text = (it: Line | null) => (it ? `${it.side === "before" ? it.old : it.n}${it.text}` : "");

describe("a change", () => {
  const diff = new Diff(HUNKS, null);

  test("is one column with the numbers of both sides", () => {
    expect(diff.rows(1).map((it) => (it.kind === "line" ? text(it.line) : it.kind === "gap" ? `-- ${it.name}` : "?")))
      .toEqual(["-- fn one()", "4a", "5b", "6c", "5B", "6", "7d", "-- ", "19x", "20y"]);
  });
  test("is two columns, where what came stands beside what went", () => {
    expect(diff.rows(2).flatMap((it) => (it.kind === "pair" ? [[it.before, it.after].map(text).join("|")] : [])))
      .toEqual(["4a|4a", "5b|5B", "6c|", "6|6", "7d|7d", "19x|19x", "|20y"]);
  });
  test("is picked inside one hunk", () => {
    expect(reach(diff, 1, 7, null)).toEqual({ a: 1, b: 5, side: null });
    expect(reach(diff, 7, 0, null)).toEqual({ a: 7, b: 6, side: null });
    expect(blockAt(diff, 2, null)).toEqual({ a: 0, b: 3, side: null });
  });
  test("is sent as the lines that the file has now", () => {
    expect(excerptOf(diff, { a: 3, b: 0, side: null }, "f")).toEqual({
      name: "Lines 4 to 5", excerpt: { path: "f", first: 4, last: 5, text: "a\nB" },
    });
  });
  test("is sent as what is gone when only that is picked", () => {
    const old = { name: "Removed lines 5 to 6", excerpt: { path: "f", first: 5, last: 6, text: "b\nc", old: true } };
    expect(excerptOf(diff, { a: 1, b: 2, side: null }, "f")).toEqual(old);
    expect(excerptOf(diff, { a: 1, b: 3, side: "before" }, "f")).toEqual(old);
  });
  test("is sent as the very text that is selected", () => {
    const it = Diff.whole("let one = 1;\nlet two = 2;\n\tthree();\nend", null);
    const of = (a: number, from: number, b: number, to: number) => excerptOf(it, { a, b, from, to, side: null }, "f");
    const part = { name: "Lines 1 to 2", excerpt: { path: "f", first: 1, last: 2, text: "one = 1;\nlet two", part: true } };
    expect(of(0, 4, 1, 7)).toEqual(part);
    // From the end to the start it is the same.
    expect(of(1, 7, 0, 4)).toEqual(part);
    expect(of(2, 1, 2, 6)).toEqual({ name: "Line 3", excerpt: { path: "f", first: 3, last: 3, text: "three", part: true } });
    // The break of a line alone does not bring the line with it, and a whole line is no part.
    expect(of(0, 12, 2, 0)).toEqual({ name: "Line 2", excerpt: { path: "f", first: 2, last: 2, text: "let two = 2;" } });
    expect(of(0, 12, 1, 0)).toBeNull();
    expect(of(1, 3, 1, 3)).toBeNull();
    const cuts = it.lines.map((line) => cutOf(line, { a: 2, b: 0, from: 1, to: 4, side: null }, null));
    expect(cuts).toEqual([[4, Infinity], [0, Infinity], [0, 1], null]);
    expect(cutOf(it.lines[0]!, { a: 0, b: 1, side: null }, null)).toBeNull();
    expect([0, 3, 4, 8, 40].map((at) => "let naïve_x = 1".slice(...wordAt("let naïve_x = 1", at)))).toEqual(["let", " ", "naïve_x", "naïve_x", ""]);
    expect(excerptOf(it, { a: 0, b: 2, side: null, words: "seen words" }, "f")).toEqual(
      { name: "Lines 1 to 3", excerpt: { path: "f", first: 1, last: 3, text: "seen words", part: true } });
    // Of a change, what the file has goes, and otherwise what is gone.
    expect(excerptOf(diff, { a: 1, b: 2, from: 0, to: 1, side: null }, "f")!.excerpt).toEqual({ path: "f", first: 5, last: 6, text: "b\nc", old: true });
  });
  test("shows no returns of a file from Windows, and any other", () => {
    const of = (...lines: string[]) => {
      const it = new Diff([{ before: 1, after: 1, lines: lines.map((one) => line("both", one)) }], null);
      return it.lines.map((one) => it.colorsOf(one).map((part) => part.text).join(""));
    };
    expect(of("a\r", "b\r")).toEqual(["a", "b"]);
    expect(of("a\r", "b").join("|")).not.toBe("a|b");
    expect(of("\u202Ea\tb")[0]).not.toContain("\u202E");
  });
  describe("with every line of its file", () => {
    // Lines 1 to 100 of which 50 and 60 changed.
    const all = Array.from({ length: 100 }, (_, at) => at + 1)
      .flatMap((n) => (n === 50 || n === 60 ? [line("before", `old ${n}`), line("after", `new ${n}`)] : [line("both", `${n}`)]));
    const near = [{ before: 47, after: 47, under: "fn a()", lines: [] }, { before: 57, after: 57, under: "fn b()", lines: [] }];
    const made = () => new Diff([{ before: 1, after: 1, lines: all }], null, near);
    const rows = (it: Diff, columns: 1 | 2 = 1) => it.rows(columns).map((row) =>
      row.kind === "gap" ? `${row.fold!.to - row.fold!.from + 1} ${row.name}`.trim()
      : row.kind === "line" ? row.line.text : `${row.before?.text}|${row.after?.text}`);
    const first = (it: Diff) => it.folds[0]!;

    test("folds what is far from a change", () => {
      const it = made();
      const around = ["47", "48", "49", "old 50", "new 50", "51", "52", "53"];
      // Three lines between the two changes are not worth a row.
      expect(rows(it)).toEqual(["46 fn a()", ...around, "54", "55", "56", "57", "58", "59", "old 60", "new 60", "61", "62", "63", "37"]);
      expect(rows(it, 2)).toContain("old 50|new 50");
      expect(it.longest).toBe(6);
    });
    test("shows more of a fold beside the changes, and at last all", () => {
      const it = made();
      it.unfold(first(it));
      expect(rows(it).slice(0, 2)).toEqual(["26 fn a()", "27"]);
      it.unfold(first(it));
      it.unfold(first(it));
      expect(rows(it)[0]).toBe("1");
      it.unfold(first(it));
      expect(rows(it).slice(-2)).toEqual(["83", "17"]);
      it.showAll();
      expect(rows(it)).toHaveLength(102);
      it.foldAll();
      expect(it.folds).toHaveLength(2);
    });
    test("is picked only as far as it is shown", () => {
      const it = made();
      const at = it.lines.find((one) => one.text === "48")!.at;
      expect(it.lines[reach(it, at, 0, null).b]!.text).toBe("47");
      expect(it.lines[reach(it, at, it.lines.length - 1, null).b]!.text).toBe("63");
      expect(it.lines[blockAt(it, at, null).a]!.text).toBe("47");
      it.showAll();
      expect(reach(it, at, 0, null).b).toBe(0);
    });
    test("has the colors of long files, a piece at a time", () => {
      const long = new Diff([{ before: 1, after: 1, lines: Array.from({ length: 9000 }, () => line("both", "let a = 1;")) }], "rust");
      expect(long.colorsOf(long.lines[8999]!)[0]).toEqual({ text: "let ", color: "--kk" });
    });
  });
  test("says why there are no lines", () => {
    const words = (it: Servo.FileDiff, status: Servo.ChangeStatus = "modified") => {
      const shown = shownOf(it, { path: "a", status });
      return shown.is === "words" ? shown.text : shown.is;
    };
    expect(words({ kind: "hunks", hunks: HUNKS })).toBe("lines");
    expect(words({ kind: "hunks", hunks: [] }, "added")).toBe("This file is empty.");
    expect(words({ kind: "hunks", hunks: [] }, "renamed")).toBe("Only its name changed.");
  });
  test("is colored by the name of its file", () => {
    expect(["a/b.rs", "Makefile", "x.mts", ".gitignore", "LICENSE"].map(languageOf)).toEqual(["rs", "makefile", "typescript", "gitignore", null]);
  });
});

test("a tree has folders first, each in a row of its own", () => {
  const paths = ["z.md", "src/ui/deep/b.ts", "src/ui/deep/a10.ts", "src/ui/deep/a9.ts", "app/x.ts", "app/lib/y.ts"];
  const rows = (shut: string[]) => treeOf(paths, new Set(shut)).map((it) => `${" ".repeat(it.depth)}${it.name}${it.kind === "folder" ? "/" : ""}`);
  expect(rows([])).toEqual(["app/", " lib/", "  y.ts", " x.ts", "src/", " ui/", "  deep/", "   a9.ts", "   a10.ts", "   b.ts", "z.md"]);
  expect(rows(["app", "src/ui"])).toEqual(["app/", "src/", " ui/", "z.md"]);
  expect(firstOf(paths)).toBe("app/lib/y.ts");
});

describe("what was changed", () => {
  const file = (path: string, content: string): Servo.ChangedFile => ({ path, status: "modified", content: ["0", content], sizes: [1, 1] });
  const world = (files: Servo.ChangedFile[], views: Servo.ChangeView[] = [{ kind: "uncommitted" }, { kind: "session" }]) => {
    const calls: string[] = [];
    const at = { files, views };
    const ask = async (method: string, params: { view?: Servo.ChangeView; set?: Servo.ChangeSet }) => {
      calls.push([method, params.view?.kind ?? params.set?.files[0]?.path].filter(Boolean).join(" "));
      if (method === "changes.views") return { views: at.views };
      if (method === "changes") return { about: "", files: at.files, view: params.view };
      return { kind: "hunks", hunks: HUNKS };
    };
    return { at, calls, it: new Changes({ ask } as unknown as Asks) };
  };

  test("is read when somebody looks, and again only when it can be different", async () => {
    const { at, calls, it } = world([file("b", "1"), file("a", "1")]);
    it.touch();
    expect(calls).toEqual([]);
    const leave = it.watch();
    await until("its lines are there", () => it.lines?.is === "lines");
    // The lines near each change, which have the names of functions, and the whole file.
    expect(calls).toEqual(["changes.views", "changes session", "changes.file a", "changes.file a"]);
    it.pick({ a: 0, b: 1, side: null });
    at.files = [file("a", "1"), file("b", "2")];
    it.touch();
    it.touch();
    await until("it is read again", () => calls.length === 6);
    await until("it has the new files", () => it.set!.files[1]!.content[1] === "2");
    // The chosen file is the same, so its lines and what is picked stay.
    expect(it.lines?.is).toBe("lines");
    expect(it.picked).not.toBeNull();
    leave();
    it.touch();
    await new Promise((done) => setTimeout(done, 450));
    expect(calls).toHaveLength(6);
    // Another program can have changed files while nobody looked.
    at.files = [file("c", "3")];
    it.watch();
    await until("it is read for another look", () => it.set!.files[0]!.path === "c");
  });
  test("is read once at a time, and once more for what changed meanwhile", async () => {
    let answer = () => {};
    let reads = 0;
    const ask = async (method: string) => {
      if (method === "changes.views") return { views: [{ kind: "session" }] };
      reads += 1;
      await new Promise<void>((done) => (answer = done));
      return { about: "", files: [], view: { kind: "session" } };
    };
    const it = new Changes({ ask } as unknown as Asks);
    it.watch();
    await until("it is being read", () => reads === 1);
    it.touch();
    it.touch();
    await new Promise((done) => setTimeout(done, 50));
    expect(reads).toBe(1);
    answer();
    await until("it is read once more", () => reads === 2);
    answer();
    await new Promise((done) => setTimeout(done, 500));
    expect(reads).toBe(2);
  });
  test("shows a file that is asked for, or says that it is not different any more", async () => {
    const { at, it } = world([file("a", "1"), file("b", "1")]);
    it.seek("b");
    it.watch();
    await until("it is read", () => it.isRead);
    expect([it.path, it.missing]).toEqual(["b", null]);
    it.seek("gone");
    await until("it says so", () => it.missing === "gone");
    expect(it.file).toBeNull();
    at.files = [file("a", "1"), file("gone", "1")];
    it.touch();
    await until("it is back", () => it.path === "gone");
    expect(it.missing).toBeNull();
    it.seek("lost");
    await until("it says so", () => it.missing === "lost");
    it.choose("a");
    expect([it.path, it.missing]).toEqual(["a", null]);
  });
  test("goes on without checkpoints, and without git", async () => {
    const { it } = world([], [{ kind: "uncommitted" }]);
    it.watch();
    await until("it is read", () => it.isRead);
    expect(it.view.kind).toBe("uncommitted");
    const none = world([], []);
    none.it.watch();
    await until("it is read", () => none.it.isRead);
    expect(none.it.set).toBeNull();
    expect(none.calls).toEqual(["changes.views"]);
  });
});

describe("points to go back to", () => {
  const row = (it: object) => it as Servo.BrowserRow;
  const points = pointsOf([
    row({ kind: "label", text: "“Then the tests…”" }), row({ id: "4", text: "Write tests", cells: [{ text: "2m" }] }),
    row({ kind: "label", text: "“Add a limit”" }), row({ id: "3", text: "Edit it" }), row({ id: "2", text: "Write it" }),
    row({ kind: "label", text: "“Start”" }), row({ id: "1", text: "Begin" }),
  ]);

  test("know their messages", () => {
    expect(points.map((it) => `${it.id} ${it.message} ${it.row}`)).toEqual(["4 Then the tests… 1", "3 Add a limit 3", "2 Add a limit 4", "1 Start 6"]);
  });
  test("one stands before all that a message did", () => {
    expect(pointBefore(points, "Add a\nlimit")?.id).toBe("2");
    expect(pointBefore(points, "Then the tests, please")?.id).toBe("4");
    expect(pointBefore(points, "Start")?.id).toBe("1");
    expect(pointBefore(points, null)?.id).toBe("4");
  });
  test("say what becomes of each file", () => {
    expect(outcomeOf([
      { type: "heading", text: "What changes" }, { type: "file", path: "a", status: "deleted", note: "Removed" }, { type: "note", text: "Saved first" },
    ] as Servo.PagePart[])).toEqual({ files: [{ path: "a", status: "deleted", note: "Removed", counts: null }], notes: ["Saved first"] });
  });
});

/** Against a real `servo rpc`, in a Git repository. */
describe.skipIf(!SERVO)("a session in a repository", { timeout: 60_000 }, () => {
  const inRepository = (replies: Reply[], run: (world: World) => Promise<void>) =>
    World.with(replies, "all", async (world) => {
      const git = (...args: string[]) =>
        execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], {
          cwd: world.project, stdio: "ignore",
          // Without the settings of whoever runs it, who may sign each commit.
          env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
        });
      git("init", "-b", "main");
      writeFileSync(join(world.project, "kept.txt"), "one\ntwo\nthree\n");
      git("add", ".");
      git("commit", "-m", "start");
      await run(world);
    });

  const work = async (it: Conversation, text: string) => {
    it.write(text);
    it.send();
    await until("Servo asks whether it can trust the repository", () => it.stage.is === "needs");
    const { need } = it.stage as { need: Servo.NeedTrust };
    it.again({ trust: { accept: true, digest: need.digest } });
    await until("the turn ends", () => linesOf(it).at(-1) === "end: completed", 15_000);
    // The end is shown a moment before the session is idle, and Servo refuses `/undo` until then.
    await until("the session is idle", () => !it.isWorking);
  };

  test("counts on its card only what its own commands changed", () =>
    inRepository([{ run: ["echo new > made.txt"] }, { text: "Done." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      await work(it, "Make a file");
      // A card leaves the changes out when the session's host takes too long, as on a busy machine.
      const changes = async () => {
        for (;;) {
          const card = await desk.server.ask("sessions.card", { id: it.session! });
          if (card.changes) return card.changes;
        }
      };
      // Servo keeps the files as the command left them a moment after it ends. What changes before that is the command's.
      expect(await changes()).toMatchObject({ files: 1, added: 1, removed: 0 });
      // Somebody else works in the same folder.
      writeFileSync(join(world.project, "kept.txt"), "one\n2\nthree\nfour\n");
      writeFileSync(join(world.project, "theirs.txt"), "x\n".repeat(500));
      expect(await changes()).toMatchObject({ files: 1, added: 1, removed: 0 });
    }));

  test("shows what it changed, opens the panel by itself, and puts it back", () =>
    inRepository(
      [{ run: ["printf 'one\\n2\\nthree\\n' > kept.txt"] }, { run: ["echo new > made.txt"] }, { text: "Done." }, { text: "Noted." }],
      async (world) => {
        const desk = await world.desk();
        const it = desk.newConversation(await desk.add(world.project));
        desk.shows(it);
        expect(it.isPanelOpen).toBe(false);
        await work(it, "Change two files");
        await until("the panel opens", () => it.isPanelOpen);
        expect(it.panelTab).toBe("Files");
        it.showPanel(true, "Changes");
        it.showPanel(false);
        it.showPanel(true);
        expect(it.panelTab).toBe("Changes");
        const leave = it.changes.watch();
        await until("both are there", () => it.changes.set?.files.length === 2);
        it.changes.choose("kept.txt");
        await until("its lines are there", () => it.changes.lines?.is === "lines");
        const { lines } = it.changes;
        expect(lines?.is === "lines" && lines.diff.lines.map((one) => `${one.side} ${one.text}`)).toEqual(["both one", "before two", "after 2", "both three"]);
        expect(it.changes.file!.causes?.at(-1)?.label).toBe("Step 1");

        it.openUndo("Change two files");
        await until("the points are there", () => it.undo?.outcome != null);
        const undo = it.undo!;
        expect(undo.points!.map((one) => one.name)).toEqual(["Step 1", "Step 1"]);
        expect(undo.chosen).toEqual(undo.points![1]);
        expect("files" in undo.outcome! && undo.outcome.files.map((one) => one.path).sort()).toEqual(["kept.txt", "made.txt"]);
        undo.toggle("kept.txt");
        await until("the lines that come back are there", () => undo.diffOf("kept.txt") !== null);
        const back = undo.diffOf("kept.txt") as Shown & { is: "lines" };
        expect(back.diff.lines.map((one) => `${one.side} ${one.text}`)).toContain("after two");
        // Another point while the lines of this one are up.
        undo.choose(undo.points![0]!);
        undo.toggle("made.txt");
        await until("the lines that go are there", () => undo.diffOf("made.txt") !== null);
        undo.choose(undo.points![1]!);
        // An answer is known by its ID. Without that one nothing is restored, and the owner reads why.
        undo.isRestoring = true;
        const answers: unknown[] = [];
        undo.asked("ui.page.ask", { question: { title: "Now?", choices: [{ label: "Restore" }] } }, (it) => answers.push(it));
        expect(answers).toEqual([{}]);
        expect(undo).toMatchObject({ isRestoring: false, said: expect.stringContaining("can't answer") });
        await undo.restore();
        await until("the dialog is gone", () => it.undo === null);
        expect(it.notice).toMatchObject({ code: "done", message: "Put 2 files back to before “Step 1”" });
        expect(readFileSync(join(world.project, "kept.txt"), "utf8")).toBe("one\ntwo\nthree\n");
        await until("nothing is changed", () => it.changes.set?.files.length === 0);
        leave();
      },
    ));

  test("names the last command that changed a file, and who did after it", () => {
    const at_ms = Date.now();
    const [mine, command] = [{ at_ms, label: "" }, { at_ms, label: "Write a.txt", call: "1" }];
    expect(changedBy(undefined)).toBeNull();
    expect(changedBy([])?.text).toBe("Changed before this session");
    expect(changedBy([mine])?.text).toBe("Changed by you or another program, just now");
    expect(changedBy([mine, command])?.text).toBe("Changed by “Write a.txt”, just now");
    expect(changedBy([command, mine])?.text).toBe("Changed by “Write a.txt”, just now, and after that by you or another program");
  });

  test("has the whole file, with what is far from the change folded, also in the dialog", () =>
    inRepository([{ run: ["seq 1 40 | sed 's/^5$/five/' > long.txt"] }, { text: "Done." }], async (world) => {
      writeFileSync(join(world.project, "long.txt"), Array.from({ length: 40 }, (_, at) => `${at + 1}\n`).join(""));
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      await work(it, "Change a line");
      const leave = it.changes.watch();
      await until("its lines are there", () => it.changes.lines?.is === "lines");
      const folded = (shown: Shown | null) => {
        const { diff } = shown as Shown & { is: "lines" };
        return [diff.lines.length, diff.rows(1).length, ...diff.folds.map((one) => [diff.lines[one.from]!.text, diff.lines[one.to]!.text])];
      };
      expect(folded(it.changes.lines)).toEqual([41, 10, ["9", "40"]]);
      it.changes.showWhole(true);
      expect(folded(it.changes.lines)).toEqual([41, 41]);
      leave();
      it.openUndo("Change a line");
      await until("the point is there", () => it.undo?.outcome != null);
      it.undo!.toggle("long.txt");
      await until("the lines that come back are there", () => it.undo!.diffOf("long.txt") !== null);
      expect(folded(it.undo!.diffOf("long.txt"))).toEqual([41, 10, ["9", "40"]]);
      it.undo!.keep();
    }));

  test("says which files the session did not change", () =>
    inRepository([{ run: ["echo new > made.txt"] }, { text: "Done." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      await work(it, "Make a file");
      // Servo records what a command changed just after it ends, and a file saved before that counts as the command's.
      const leave = it.changes.watch();
      await until("the command's file is recorded", () => !!it.changes.set?.files[0]?.causes?.at(-1)?.call);
      writeFileSync(join(world.project, "mine.txt"), "mine\n");
      it.changes.touch();
      await until("both are there", () => it.changes.set?.files.length === 2);
      it.changes.choose("mine.txt");
      expect(it.changes.file!.causes?.at(-1)?.label).toBe("");
      leave();
      it.openUndo("Make a file");
      await until("it knows whose they are", () => it.undo?.outcome != null && it.undo.others.size > 0);
      expect([...it.undo!.others]).toEqual(["mine.txt"]);
      expect("files" in it.undo!.outcome! && it.undo!.outcome.files.map((one) => one.path)).toContain("mine.txt");
      it.undo!.keep();
    }));

  test("sends picked lines while they are named", () =>
    inRepository([{ text: "Seen." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      const lines = (path: string, first: number, last: number) => ({ path, first, last, text: "two" });
      it.write("Look at");
      it.attachLines({ excerpt: lines("src/kept.txt", 2, 2) });
      it.attachLines({ excerpt: lines("src/kept.txt", 2, 2) });
      it.attachLines({ excerpt: lines("kept.txt", 2, 2), note: "Why two?" });
      it.attachLines({ excerpt: lines("kept.txt", 1, 12) });
      expect(it.draft).toBe("Look at @kept.txt:2 \n@./kept.txt:2 Why two?\n@kept.txt:1-12 ");
      expect(it.attachedCount).toBe(3);
      it.write("Look at @kept.txt:2, and @kept.txt:1-1");
      expect(it.attachedCount).toBe(1);
      await work(it, it.draft);
      const [block] = it.transcript.rows.flatMap((row) => (row.kind === "block" && row.block.kind === "user" ? [row.block] : []));
      expect(JSON.stringify(block)).toContain("src/kept.txt");
    }));

  test("leaves the files as they are, also while it looks", () =>
    inRepository([{ run: ["echo new > made.txt"] }, { text: "Done." }], async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      await work(it, "Make a file");
      it.openUndo();
      it.undo!.keep();
      expect(it.undo).toBeNull();
      it.openUndo();
      await until("the points are there", () => it.undo?.outcome != null);
      it.undo!.toggle("made.txt");
      it.undo!.keep();
      await until("Servo takes another command", () => it.undo === null);
      it.openUndo();
      await until("it opens once more", () => it.undo?.outcome != null);
      it.undo!.keep();
      expect(readFileSync(join(world.project, "made.txt"), "utf8")).toBe("new\n");
      expect(it.notice).toBeNull();
    }));
});
