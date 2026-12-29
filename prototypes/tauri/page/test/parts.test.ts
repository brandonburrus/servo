import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { askOf } from "../src/model/ask";
import { refusal } from "../src/model/conversation";
import { type Own, ownLists, ownSpaces } from "../src/model/desk";
import { DOTS, FRONT, SIDE, SWAY_TIME, TURN_TIME, facesAt } from "../src/model/mark";
import { alertOf, destination, isTitle, parse, plain } from "../src/model/rich";
import { output, spelled, spelledWith } from "../src/model/seen";
import { linesOf } from "../src/model/server";
import { type Lists, heldAs, listsOf } from "../src/model/sidebar";
import { partsOf } from "../src/model/typed";
import * as Words from "../src/model/words";

const row = (
  id: string, minute: number, more: Partial<Servo.SessionRow> = {},
): Servo.SessionRow => {
  const at = `2026-12-01T10:${String(minute).padStart(2, "0")}:00.000Z`;
  return {
    api: "messages", created_at: at, cwd: more.root ?? "/a", id, model: "m", provider: "p",
    root: "/a", servo_version: "0", status: "active", title: `The ${id}`, updated_at: at, ...more,
  };
};
const now = (state: Servo.RunState, more: Partial<Servo.Now> = {}): Servo.Now => ({
  agents: 0, attended: false, since: "2026-12-01T09:00:00Z", state, surfaces: 0, ...more,
});
const lists = (
  rows: Servo.SessionRow[], more: Partial<Parameters<typeof listsOf>[2]> = {},
  spaces: Servo.Workspace[] = [],
): Lists => listsOf(rows, spaces, { seen: new Map(), inView: new Set(), whole: new Set(), ...more });
const names = (all: { name: string }[]) => all.map((it) => it.name);

describe("the sidebar", () => {
  test("has the latest workspace and session first, and no agents", () => {
    const { groups } = lists(
      [row("one", 1), row("two", 5), row("b", 3, { root: "/b" }), row("x", 9, { parent_id: "one" })],
      {}, [{ name: "Empty", root: "/c" }],
    );
    expect(names(groups)).toEqual(["a", "b", "Empty"]);
    expect(names(groups[0]!.items)).toEqual(["The two", "The one"]);
  });

  test("shows only so many, and always those that work", () => {
    const rows = Array.from({ length: 30 }, (_, at) => row(`s${at}`, at));
    rows[2] = { ...rows[2]!, running: now("working") };
    const [group] = lists(rows).groups;
    expect([group!.items.length, group!.more, group!.items.at(-1)!.mark]).toEqual([10, 20, "working"]);
    const [whole] = lists(rows, { whole: new Set(["/a"]) }).groups;
    expect([whole!.items.length, whole!.more]).toEqual([30, 0]);
  });

  test("has what waits first, and moves none of it under the pointer", () => {
    const waits = (since: string) => now("needs_you", { line: "Run it?", since });
    const rows = [
      row("one", 1), row("two", 5, { running: waits("2026-12-01T11:30:00Z") }),
      row("b", 3, { root: "/b", running: waits("2026-12-01T11:10:00Z") }),
    ];
    const before = lists(rows);
    expect(names(before.waiting)).toEqual(["The b", "The two"]);
    expect(before.groups.map((it) => [it.root, it.waiting])).toEqual([["/a", 1], ["/b", 1]]);
    rows[0] = { ...rows[0]!, running: waits("2026-12-01T11:40:00Z") };
    rows[2] = { ...rows[2]!, running: null };
    const after = lists(rows, { held: new Set(before.waiting.map((it) => it.id)) });
    expect(names(heldAs(after, before).waiting)).toEqual(["The b", "The two"]);
  });

  test("has news until it is seen", () => {
    const event = { at: "2026-12-01T10:30:00Z", kind: "finished", line: "Done" };
    const rows = [row("s", 1, { running: now("idle", { event }) })];
    const mark = (seen: string | null, inView: string[] = []) =>
      lists(rows, {
        seen: new Map(seen ? [["s", Date.parse(seen)]] : []), inView: new Set(inView),
      }).groups[0]!.items[0]!.mark;
    expect(mark(null)).toBe("finished");
    expect(mark("2026-12-01T10:29:00Z")).toBe("finished");
    expect(mark("2026-12-01T10:31:00Z")).toBeUndefined();
    expect(mark(null, ["s"])).toBeUndefined();
  });

  test("lists only what the app set up", () => {
    const rows = [row("mine", 1), row("terminal", 5), row("b", 3, { root: "/b" })];
    const own: Own = { roots: ["/a", "/c"], sessions: ["mine", "b"], showsTerminal: false, closed: [] };
    const listed = (it: Own) => rows.filter((one) => ownLists(it, one)).map((one) => one.id);
    expect(listed(own)).toEqual(["mine"]);
    expect(listed({ ...own, showsTerminal: true })).toEqual(["mine", "terminal"]);
    expect(names(ownSpaces(own, [{ name: "Public API", root: "/a" }]))).toEqual(["Public API", "c"]);
  });

  test("keeps its order while it is held", () => {
    const before = lists([row("one", 1), row("two", 2)]);
    const after = lists([row("one", 9), row("three", 10), row("b", 11, { root: "/b" })]);
    expect(after.groups.map((it) => it.root)).toEqual(["/b", "/a"]);
    const held = heldAs(after, before).groups;
    expect(held.map((it) => it.root)).toEqual(["/a", "/b"]);
    expect(names(held[0]!.items)).toEqual(["The one", "The three"]);
  });
});

const live = (content: object): Servo.Block =>
  ({ id: "0.9", order: 9, state: "live", text: "", ...content }) as Servo.Block;

describe("a card", () => {
  const listens = (ports: number[]) =>
    askOf(live({ kind: "grant", grant_id: "g", request: { type: "listen", command: "npm run dev", ports } }), () => undefined)!;

  test("asks about a job that listens", () => {
    const ask = listens([5173, 5174, 9000]);
    expect(ask.title).toBe("Let this job listen on ports 5173, 5174 and 9000?");
    expect(ask.choices.map((it) => (it.answer as Servo.AnswerDecision).decision))
      .toEqual(["deny", "project", "session", "once"]);
    expect(listens([80]).title).toBe("Let this job listen on port 80?");
  });

  test("lets nobody allow what it can't show", () => {
    const grant = askOf(live({ kind: "grant", grant_id: "g", request: { type: "new" } }), () => undefined);
    expect(grant!.choices.map((it) => it.kind)).toEqual(["no"]);
    const page = proposal([{ type: "unknown" }]);
    expect([page.page, page.question!.choices]).toEqual([undefined, ["Leave it off"]]);
  });

  const proposal = (lines: object[]) =>
    askOf(live({
      kind: "question", call_id: "c", choices: ["Turn it on", "Leave it off"], own_words: true,
      page: {
        about: "Every day at 9:00", path: ["Proposed automation", "digest"],
        sections: [{ lines, title: "What it may do" }],
      },
      question: "Turn on digest?", question_id: "q", warning: "It runs while you are away",
    }), () => undefined)!;

  test("says all that a page changes", () => {
    const ask = proposal([
      { type: "field", name: "Permissions", value: "all", warns: true },
      { type: "text", text: "Do it.\nWhat it may do" }, { type: "added", text: "new" },
    ]);
    expect(ask.page).toBe(
      "Proposed automation › digest\nEvery day at 9:00\n\nWhat it may do\n  Permissions: all\n  Do it.\n  What it may do\n  + new",
    );
    expect(ask.marks.map((it) => ask.page!.slice(it.from, it.to))).toEqual(["Permissions: all"]);
    expect(ask.question!.takesWords).toBe(false);
  });

  const asks = (item: object, more: object = {}) =>
    askOf(live({
      kind: "permission", permission_id: "p", line: "é; git push\u202e",
      items: [{ kind: "command", verdict: "ask", cause: { type: "mode", mode: "manual" }, ...item }],
      ...more,
    }), () => undefined)!;

  test("marks the part that asks, and keeps a rule only when it can be read", () => {
    const ask = asks({ start: 4, end: 12, suggested: "git push" });
    expect(ask.command).toBe("é; git push\\u{202e}");
    expect(ask.marks.map((it) => ask.command!.slice(it.from, it.to))).toEqual(["git push"]);
    expect(ask.choices.map((it) => it.kind)).toEqual(["no", "always", "session", "once"]);
    expect(asks({ suggested: "git\u200b" }).choices.map((it) => it.kind)).toEqual(["no", "once"]);
    expect(asks({ suggested: "git" }, { unreadable: "a heredoc" }).rules).toEqual([]);
    const guarded = asks({ suggested: "git", cause: { type: "guard", reason: "it pushes" } });
    expect(guarded.choices.map((it) => it.kind)).toEqual(["no", "session", "once"]);
    expect(guarded.reasons).toEqual(["It pushes"]);
  });

  test("offers a rerun only as far as it can be read", () => {
    const rerun = (detail: object) =>
      askOf(live({ kind: "sandbox", approval_id: "a", call_id: "c", detail }), () => undefined)!;
    const denied = { denials: [{ operation: "write", target: "/x" }], exit_code: 1 };
    const named = (it: { choices: { name: string }[] }) => names(it.choices);
    expect(named(rerun({ ...denied, grant: { write: ["/x"] } })))
      .toEqual(["No", "Once, without the sandbox", "Once, and allow this"]);
    expect(named(rerun({ ...denied, guarded: true, grant: { write: ["/x"] } })))
      .toEqual(["No", "Once, and allow this"]);
    const many = Array.from({ length: 9 }, (_, at) => `/${at}`);
    expect(named(rerun({ ...denied, grant: { write: many } })))
      .toEqual(["No", "Once, without the sandbox"]);
  });
});

describe("words", () => {
  test("times and costs", () => {
    expect([999, 4250, 185_000].map(Words.took)).toEqual(["999ms", "4.2s", "3m 05s"]);
    expect([9, 185, 3840].map(Words.clock)).toEqual(["9s", "3m 05s", "1h 04m"]);
    expect([0, 879_990_000, 1_844_000_000_000, 12_005_000_000_000, 1_234_560_000_000_000].map(Words.cost))
      .toEqual(["$0.00", "<$0.01", "$1.84", "$12.01", "$1,234.56"]);
  });

  test("languages have their names", () => {
    expect(["rust", "ts", "sh", "JSON", "zig", "constructor"].map(Words.language))
      .toEqual(["Rust", "TypeScript", "Shell", "JSON", "Zig", "Constructor"]);
  });

  test("folded work", () => {
    expect(Words.folded({ commands: 3, thought_ms: 4200 })).toBe("Thought for 4.2s and ran 3 commands");
    expect(Words.folded({ agents_started: 2, commands: 1, skills: 1 }))
      .toBe("Ran 1 command, loaded 1 skill, started 2 agents");
    expect(Words.folded({})).toBe("");
  });

  test("lines that a terminal runs are not sent", () => {
    for (const line of ["/help", "/model opus", "/plugin:skill now", "!ls", "! git status"])
      expect(refusal(line), line).not.toBeNull();
    for (const line of ["Read /etc/hosts", "/etc/hosts is wrong", "/a.txt", "/", "!", "/2", "Go! /x"])
      expect(refusal(line), line).toBeNull();
  });
});

describe("text from elsewhere", () => {
  test("hidden characters are spelled out, and marks follow", () => {
    expect(spelled("a\tb\nc\u202ed\u00a0é")).toBe("a\\tb\nc\\u{202e}d\\u{a0}é");
    const text = "\u200b😀rm x";
    const start = new TextEncoder().encode(text).length - 4;
    const it = spelledWith(text, [{ from: start, to: start + 2 }]);
    expect(it.text.slice(it.marks[0]!.from, it.marks[0]!.to)).toBe("rm");
  });

  test("output loses what steers a terminal", () => {
    expect(output("a\x1b[31;1mred\x1b[0m\r\nb\tc")).toBe("ared\nb\tc");
    expect(output("x\n10%\r50%\rdone")).toBe("x\ndone");
    expect(output("\x1b]8;;http://x\x1b\\link\x1b]8;;\x07!\x1b[")).toBe("link!");
  });

  test("only some links open", () => {
    expect(destination("https://x.y")).toBe("https://x.y/");
    for (const it of ["file:///etc/passwd", "servo://x", "javascript:alert(1)", "/x"])
      expect(destination(it), it).toBeNull();
  });
});

describe("Markdown", () => {
  test("a line that is only bold is a title", () => {
    const said = parse("**b**\n\n**c**:\n\n**d `e` *f***\n\n**g** h\n\ni **j**").children
      .filter((it) => it.type === "paragraph" && isTitle(it)).map(plain);
    expect(said).toEqual(["b", "c:", "d e f"]);
  });

  test("alerts have their names", () => {
    const found = parse("> [!WARNING]\n> A **clock** is off.\n>\n> - one\n\n> [!no] it\n\n> [!NOTE] x")
      .children.map((it) => (it.type === "blockquote" ? alertOf(it) : null));
    expect(found.map((it) => it?.alert)).toEqual(["warning", undefined, undefined]);
    expect(found[0]!.children.map(plain)).toEqual(["A clock is off.", "one"]);
  });

  test("text that nests too deep is shown as it is", () => {
    for (const one of [">", "- ", "[", "*a ", "1. "]) {
      const text = one.repeat(20_000);
      const { children } = parse(text);
      expect([children.length, children[0]!.type, plain(children[0]!)]).toEqual([1, "paragraph", text]);
    }
    expect(parse("**a** and _b_ in `c` [d](e) ".repeat(500)).children[0]).toHaveProperty("children.length", 3999);
    expect(parse("-".repeat(5000)).children[0]!.type).toBe("thematicBreak");
  });

  test("an unfinished reply is read", () => {
    expect(parse("Here:\n\n```py\nprint(").children.map((it) => it.type)).toEqual(["paragraph", "code"]);
    expect(parse("").children).toEqual([]);
  });
});

describe("what is typed", () => {
  const said = (text: string) =>
    partsOf(text).filter((it) => it.kind !== "mark").map((it) => `${it.kind}: ${text.slice(it.from, it.to)}`);

  test("looks like what it will be", () => {
    expect(said("# Plan\nTwo **small** things, *now*:\n- Put `LEEWAY **x**` in\n2. ~~no~~\n> why")).toEqual([
      "heading: # Plan", "strong: **small**", "emphasized: *now*", "item: -", "code: `LEEWAY **x**`",
      "item: 2.", "struck: ~~no~~", "quote: > why",
    ]);
  });
  test("is plain where it only looks like it", () => {
    for (const text of ["a * b * c", "snake_case_name", "#1 and #2", "2 ** 3 ** 4", "it's 3.5", "`", ""])
      expect(said(text), text).toEqual([]);
  });
  test("is code until its fence closes", () => {
    expect(said("```rust\nlet **a**\n```\n**b**")).toEqual(["code: let **a**\n", "strong: **b**"]);
    expect(said("```\n# one\n# two")).toEqual(["code: # one\n", "code: # two"]);
  });
});

test("a long message goes in pieces that cut no character", () => {
  const text = "añ😀".repeat(100_000);
  const lines = linesOf({ method: "x", params: { text } }, () => 7);
  expect(lines.length).toBeGreaterThan(2);
  const pieces = lines.map((it) => JSON.parse(it).params as Servo.Piece);
  expect(JSON.parse(pieces.map((it) => it.data).join("")).params.text).toBe(text);
  expect(pieces.map((it) => it.last)).toEqual([...pieces.slice(1).map(() => false), true]);
  expect(linesOf({ method: "x" }, () => 7)).toEqual(['{"jsonrpc":"2.0","method":"x"}']);
});

test("the mark sways, turns, and has depth", () => {
  const count = (faces: Uint8Array, face: number) => faces.filter((it) => it === face).length;
  expect(facesAt(0)).not.toEqual(facesAt(0.8));
  expect(facesAt(0)).toEqual(facesAt(SWAY_TIME * TURN_TIME));
  for (let time = 0; time < 32; time += 2.8) {
    const faces = facesAt(time);
    expect(count(faces, FRONT)).toBeGreaterThan(1500);
    expect(count(faces, FRONT)).toBeGreaterThan(count(faces, SIDE));
    expect(faces.slice(0, DOTS).filter(Boolean).length).toBeLessThan(14);
  }
  expect(count(facesAt(0), SIDE)).toBeGreaterThan(count(facesAt(SWAY_TIME / 4), SIDE));
});
