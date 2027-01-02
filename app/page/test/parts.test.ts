import { readFileSync, readdirSync } from "node:fs";
import type * as Servo from "servo-protocol";
import { briefly } from "../src/model/manage";
import { describe, expect, test } from "vitest";
import { askOf } from "../src/model/ask";
import { Desk } from "../src/model/desk";
import { type Own, ownLists, ownSpaces } from "../src/model/sidebar";
import type { Look } from "../src/model/look";
import { DOTS, FRONT, SIDE, SWAY_TIME, TURN_TIME, facesAt } from "../src/model/mark";
import { type Tag, namedIn } from "../src/model/html";
import { alertOf, destination, isTitle, parse, plain, settled } from "../src/model/rich";
import { output, spelled, spelledWith } from "../src/model/seen";
import { Problem, linesOf } from "../src/model/server";
import { type Lists, VIEW, type View, heldAs, itemsOf, listsOf } from "../src/model/sidebar";
import { COMMAND, isShell, nextLine, partsOf } from "../src/model/typed";
import * as Words from "../src/model/words";
import { NodeHost } from "./world";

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

const LOOK: Look = { lights: "monotone", theme: "system" };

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

  test("has what stopped after what waits, until the owner has seen it", () => {
    const event = (kind: Servo.LastEventKind, line: string) => now("idle", { event: { at: "2026-12-01T10:00:00Z", kind, line } });
    const rows = [
      row("failed", 9, { running: event("error", "Stopped: error") }), row("paused", 8, { running: event("needs_you", "Needs you: Auto-Merge is paused") }),
      row("goal", 7, { running: event("needs_you", "Needs you: the goal needs input") }), row("asks", 6, { running: now("needs_you", { since: "2026-12-02T09:00:00Z" }) }),
      row("ran", 5, { running: event("error", "Stopped: error"), source: "automation" }), row("over", 4, { running: event("needs_you", "Needs you: question") }),
    ];
    const { waiting, groups } = lists(rows);
    expect(waiting.map((it) => [it.id, it.mark])).toEqual([["asks", "needsYou"], ["failed", "failed"], ["goal", "paused"], ["paused", "paused"]]);
    // Only an answer that is needed counts.
    expect(groups.map((it) => [it.waiting, names(it.items)])).toEqual([[1, ["The ran", "The over"]]]);
    const seen = new Map(rows.map((it) => [it.id, Date.parse("2026-12-01T11:00:00Z")]));
    expect(lists(rows, { seen }).waiting.map((it) => it.id)).toEqual(["asks"]);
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

  test("is grouped, ordered and filtered as the owner has it", () => {
    const rows = [
      row("b", 1, { pinned: true, branch: "main" }), row("a", 2, { branch: "main" }), row("c", 3, { branch: "fix", root: "/b" }),
      row("d", 4, { archived: true }), row("w", 0, { running: now("working"), branch: "main" }), row("q", 5, { running: now("needs_you"), pinned: true }),
    ];
    const seen = (view: Partial<View>) => lists(rows, { view: { ...VIEW, ...view } });
    const plain = seen({});
    expect(names(plain.waiting)).toEqual(["The q"]);
    expect(names(plain.pinned)).toEqual(["The b"]);
    expect(names(itemsOf(plain)).includes("The d")).toBe(false);
    expect(seen({ archived: true }).groups.flatMap((it) => names(it.items))).toContain("The d");

    const one = seen({ group: "none", sort: "name" });
    expect(one.sections.map((it) => names(it.items))).toEqual([["The a", "The c", "The w"]]);
    expect(one.groups.flatMap((it) => it.items)).toEqual([]);
    expect(seen({ group: "status" }).sections.map((it) => [it.id, names(it.items)])).toEqual([["working", ["The w"]], ["idle", ["The c", "The a"]]]);

    // What waits for the owner is there whatever they look for.
    const main = seen({ branches: ["main"], states: ["idle"] });
    expect([names(main.waiting), names(main.pinned), main.groups.map((it) => [it.name, names(it.items), it.isOff])]).toEqual([
      ["The q"], ["The b"], [["a", ["The a"], false], ["b", [], true]],
    ]);
  });

  test("a terminal's sessions come and go with the switch in the settings", async () => {
    const host = new NodeHost("/bin/sh", {}, "/tmp");
    const heard: ((look: Look) => void)[] = [];
    Object.assign(host, {
      look: async (it: (look: Look) => void) => (heard.push(it), { ...LOOK, terminal: true }),
    });
    const desk = new Desk(host);
    desk.server.start = async () => {};
    await desk.start();
    desk.own = { roots: ["/a"], sessions: ["mine"], closed: [] };
    for (const it of [row("mine", 1), row("terminal", 5)]) desk["rows"].set(it.id, it);
    const ids = () => desk.items().map((it) => it.id).sort();
    expect(ids()).toEqual(["mine", "terminal"]);
    heard.forEach((it) => it(LOOK));
    expect(ids()).toEqual(["mine"]);
    heard.forEach((it) => it({ ...LOOK, terminal: true }));
    expect(ids()).toEqual(["mine", "terminal"]);
  });

  test("lists only what the app set up", () => {
    const rows = [row("mine", 1), row("terminal", 5), row("b", 3, { root: "/b" })];
    const own: Own = { roots: ["/a", "/c"], sessions: ["mine", "b"], closed: [] };
    const listed = (shows: boolean) => rows.filter((one) => ownLists(own, one, shows)).map((one) => one.id);
    expect(listed(false)).toEqual(["mine"]);
    expect(listed(true)).toEqual(["mine", "terminal"]);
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
    expect(ask.sheet).toMatchObject({ title: "Every day at 9:00", path: ["Proposed automation", "digest"] });
    expect(ask.sheet!.sections[0]!.lines).toHaveLength(3);
    // Neither a row nor a notice of the system has room for all of it.
    expect(briefly(ask)).toBeNull();
    expect(ask.question!.takesWords).toBe(false);
  });

  test("a question for a secret has no field, which would show it", () => {
    const ask = askOf(live({
      kind: "question", call_id: "c", question: "Paste the key", question_id: "q", secret: true, one_line: true,
    }), () => undefined)!;
    expect(ask.question!.takesWords).toBe(false);
    expect(ask.reasons).toEqual(["This app cannot hide what you type. Answer it in a terminal"]);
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
    expect(Words.folded({ commands: 3, thought_ms: 4200 })).toBe("Thought for 4.2s, ran 3 commands");
    expect(Words.folded({ agents_started: 2, commands: 1, skills: 1 }))
      .toBe("Ran 1 command, loaded 1 skill, started 2 agents");
    expect(Words.folded({ commands: 1, web_pages: 1 })).toBe("Ran 1 command, read 1 web page");
    expect(Words.folded({ web_pages: 2 })).toBe("Read 2 web pages");
    expect(Words.folded({})).toBe("");
  });

  test("a command or a shell line begins the message", () => {
    for (const line of ["/help", "/model opus", "/plugin:skill now", "!ls", "! git status"])
      expect(COMMAND.test(line) || isShell(line), line).toBe(true);
    for (const line of ["Read /etc/hosts", "/etc/hosts is wrong", "/a.txt", "/", "/2", "Go! /x"])
      expect(COMMAND.test(line) || isShell(line), line).toBe(false);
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

  /** `name(children)` for each tag and part, for a test to compare. */
  const shape = (it: { type: string }): string => {
    if (it.type === "text") return JSON.stringify((it as { value: string } & typeof it).value);
    const children = (it as { children?: { type: string }[] } & typeof it).children?.map(shape).join(" ") ?? "";
    return `${it.type === "tag" ? `<${(it as Tag).name}>` : it.type}(${children})`;
  };
  const shapes = (markdown: string) => parse(markdown).children.map(shape);

  test("a tag that GitHub knows holds what stands between it", () => {
    expect(shapes("<details>\n<summary>Toggle</summary>\n\nHidden **one**.\n\n</details>\n\nAfter")).toEqual([
      '<details>(<summary>("Toggle") paragraph("Hidden " strong("one") "."))', 'paragraph("After")',
    ]);
    expect(shapes("H<sub>2</sub>O<br>a &amp; b")).toEqual(['paragraph("H" <sub>("2") "O" <br>() "a & b")']);
    expect(shapes("<ul><li>a<li>b &lt;</ul>")).toEqual(['<ul>(<li>("a") <li>("b " "<"))'].map((it) => it.replace('"b " "<"', '"b <"')));
    // It is still written, or ends what never began.
    expect(shapes("<details><summary>One</summary>\n\ntext")).toEqual(['<details>(<summary>("One") paragraph("text"))']);
    expect(shapes("a</b> <i>b")).toEqual(['paragraph("a" " " <i>("b"))']);
  });

  test("other HTML is only text, and no attribute goes on but a few", () => {
    for (const it of ["<script>alert(1)</script>", "<iframe src=x></iframe>", "<style>a{}</style>", "<svg onload=x>", "a Vec<String> b"])
      expect([parse(it).children.length, plain(parse(it))], it).toEqual([1, it]);
    expect(parse("<!-- hidden -->").children).toEqual([]);
    const [first] = parse('<p align="center" style="position:fixed" onclick="x" id="a" class="b">t</p>').children;
    const { position: _, children: __, ...rest } = first as Tag;
    expect(rest).toEqual({ type: "tag", name: "p", align: "center" });
    const [picture] = parse('<picture><source media="(prefers-color-scheme: dark)" srcset="d.png 1x, e.png 2x"><img src="l.png" width="80%" height="9em" onerror="x" loading="eager"></picture>').children;
    const tags = (picture as unknown as Tag & { children: Tag[] }).children[0]!.children.map(({ position: _, children: __, ...it }: any) => it);
    expect(tags).toEqual([{ type: "tag", name: "source", look: "dark", href: "d.png" }, { type: "tag", name: "img", href: "l.png", width: "80%" }]);
    const deep = parse("<div>".repeat(5000));
    expect(shape(deep).match(/<div>/g)!.length).toBe(40);
  });

  test("a tag that is still written waits until it is whole", () => {
    for (const it of ["<", "</", "<det", "</details", '<a href="https://x', '<p align="center" '])
      expect(settled(`Text ${it}`), it).toBe("Text ");
    for (const it of ["", "a < b", "<b>", "a <- b", "1 <2", "</details>"]) expect(settled(it), it).toBe(it);
  });

  test("footnotes and named links are found, in the order they are named", () => {
    const { links, notes } = namedIn(parse("a[^b] c[^a] [x][Y]\n\n[^a]: one\n[^b]: two\n[^never]: three\n\n[y]: https://x.y"));
    expect(notes.map((it) => plain(it))).toEqual(["two", "one"]);
    expect([...links].map(([name, it]) => [name, it.url])).toEqual([["y", "https://x.y"]]);
    expect(namedIn(parse("a[^b]")).notes).toEqual([]);
  });

  test("an unfinished reply is read", () => {
    expect(parse("Here:\n\n```py\nprint(").children.map((it) => it.type)).toEqual(["paragraph", "code"]);
    expect(parse("").children).toEqual([]);
  });
});

describe("what is typed", () => {
  const said = (text: string, caret?: number) =>
    partsOf(text, caret).filter((it) => it.kind !== "mark").map((it) => `${it.kind}: ${text.slice(it.from, it.to)}`);
  const marks = (text: string) => partsOf(text).filter((it) => it.kind === "mark").map((it) => text.slice(it.from, it.to)).sort();

  test("looks like what it will be", () => {
    expect(said("# Plan\nTwo **small** things, *now*:\n- Put `LEEWAY **x**` in\n2. ~~no~~\n> why\n- [x] done\n\n---")).toEqual([
      "heading: # Plan", "strong: **small**", "emphasized: *now*", "item: - Put `LEEWAY **x**` in", "code: `LEEWAY **x**`",
      "item: 2. ~~no~~", "struck: ~~no~~", "quote: > why", "task: - [x] done", "rule: ---",
    ]);
    expect(said("***both***")).toEqual(["strong: ***both***", "emphasized: ***both***"]);
    expect(said("**a *b* c**")).toEqual(["strong: **a *b* c**", "emphasized: *b*"]);
    expect(partsOf("- a\n  - b").filter((it) => it.kind === "item").map((it) => it.level)).toEqual([0, 1]);
  });
  test("has marks that go out of sight", () => {
    expect(marks("## a **b** `c`")).toEqual(["## ", "**", "**", "`", "`"]);
    expect(marks("see [it](https://a.b/c_(d))")).toEqual(["[", "](https://a.b/c_(d))"]);
    expect(marks("- [ ] a")).toEqual(["- [ ] "]);
  });
  test("is plain where it only looks like it", () => {
    for (const text of [
      "a * b * c", "snake_case_name", "#1 and #2", "2 ** 3 ** 4", "it's 3.5", "`", "", "*.ts,*.js", "src/**/*.ts and **/*.js", "__init__.py", "a\n---",
      "a ![a](b)", "-5", "x = a*b*c",
    ]) expect(said(text), text).toEqual([]);
  });
  test("has links, with a name and without", () => {
    expect(said("[a b](https://x.y) or https://x.y/z.")).toEqual(["link: a b", "link: https://x.y/z"]);
    expect(said("`https://x.y`")).toEqual(["code: `https://x.y`"]);
  });
  test("is bold or code from its first mark on while it is typed at the end of a line", () => {
    const open = (text: string, caret = text.length) => said(text, caret).filter((it) => /^(code|strong)/.test(it)).map((it) => it.replace(/^\w+: /, ""));
    expect(open("use `co")).toEqual(["`co"]);
    expect(open("a **bo")).toEqual(["**bo"]);
    expect(open("`a` and ``b `c")).toEqual(["`a`", "``b `c"]);
    expect(open("one `two\nthree", 8)).toEqual(["`two"]);
    // Its words are not all there is, it is closed, or nothing is in it.
    expect(open("put ` before", 5)).toEqual([]);
    expect(open("use `co` now")).toEqual(["`co`"]);
    expect(open("use `")).toEqual([]);
    expect(open("in **/a")).toEqual([]);
    expect(partsOf("a **bo and", 10).find((it) => it.kind === "strong")?.isOpen).toBe(true);
    expect(partsOf("a **bo**", 8).find((it) => it.kind === "strong")?.isOpen).toBeUndefined();
  });
  test("has no styles of words in a line that is very long", () => {
    const long = `**a** ${"b".repeat(4000)}`;
    expect(said(`${long}\n**c**`)).toEqual(["strong: **c**"]);
    expect(said(`- ${long}`).map((it) => it.slice(0, 5))).toEqual(["item:"]);
  });
  test("is code until its fence closes", () => {
    expect(said("```rust\nlet **a**\n```\n**b**")).toEqual(["fence: ```rust", "block: let **a**", "fence: ```", "strong: **b**"]);
    expect(said("```\n# one\n# two")).toEqual(["fence: ```", "block: # one", "block: # two"]);
    expect(partsOf("```rust\na\n```").map((it) => [it.edge, it.language])).toEqual([["first", "rust"], [undefined, undefined], ["last", undefined]]);
    expect(partsOf("```").map((it) => it.edge)).toEqual(["both"]);
  });
  test("goes on with its list or quote in the next line, and ends it with an empty one", () => {
    const next = (text: string, at = text.length) => nextLine(text, at);
    expect(next("- a")).toEqual({ insert: "\n- ", from: 3 });
    expect(next("  9. a")).toEqual({ insert: "\n  10. ", from: 6 });
    expect(next("- [x] a")).toEqual({ insert: "\n- [ ] ", from: 7 });
    expect(next("> a")).toEqual({ insert: "\n> ", from: 3 });
    expect(next("a\n- ")).toEqual({ insert: "", from: 2 });
    for (const text of ["a", "", "# a", "```\n- a", "!- a"]) expect(next(text), text).toBeNull();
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

test("what stands by itself begins with a capital, unless a name does", () => {
  const said = {
    "couldn't reach GitHub": "Couldn't reach GitHub", "usage: /config": "Usage: /config", "gh isn't installed": "gh isn't installed",
    "src/a.rs is gone": "src/a.rs is gone", "`ls` failed": "`ls` failed", "macOS asks you": "macOS asks you", "3 files": "3 files", "": "",
  };
  for (const [text, is] of Object.entries(said)) expect(Words.sentence(text)).toBe(is);
  expect(Words.told(new Problem("the key is wrong", "add another one"))).toBe("The key is wrong. Add another one");
  expect(Words.told(new Problem("nothing came back"))).toBe("Nothing came back");
});

test("a spinner says that a session or a program of it works, and never that something loads", () => {
  const folder = new URL("../src/ui/", import.meta.url);
  const files = readdirSync(folder).filter((it) => readFileSync(new URL(it, folder), "utf8").includes('of="SPIN"'));
  // What loads has a shape of `Coming.tsx`. The checks of a pull request run on GitHub, so their icon is still.
  expect(files.sort()).toEqual(["Agents.tsx", "Canvas.tsx", "FlowDiagram.tsx", "FlowRun.tsx", "JobList.tsx", "PageParts.tsx", "PlanCard.tsx", "PullEdit.tsx", "Reflection.tsx", "Rows.tsx", "Session.tsx", "Side.tsx", "Sidebar.tsx", "Terminal.tsx", "TopGroup.tsx", "Web.tsx", "Workflows.tsx"]);
});
