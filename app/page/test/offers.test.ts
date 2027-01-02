import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { commandOffers, commandsSource, valuesSource } from "../src/model/commands";
import { namedOf } from "../src/model/mentions";
import { Finder, type Offer, type Offers, type Source, fitting } from "../src/model/offers";

const key = (it: string, more: object = {}) => ({ key: it, shiftKey: false, metaKey: false, altKey: false, ctrlKey: false, ...more });
const slash = (name: string, more: Partial<Servo.SlashState> = {}): Servo.SlashState =>
  ({ name, summary: `About ${name}`, usage: "", cancellable: false, echoed: true, ...more });

function field(sources: Source[]) {
  const now = { text: "", at: 0 };
  const finder = new Finder(sources, (text, at) => {
    Object.assign(now, { text, at });
    finder.look(text, at);
  });
  const type = (text: string, at = text.length) => {
    Object.assign(now, { text, at });
    finder.look(text, at);
  };
  return { now, finder, type, names: () => finder.offers?.rows.map((it) => it.name) };
}

function commands(all: Servo.SlashState[] | null = null) {
  const ran: string[] = [];
  return { ran, ...field([commandsSource(() => commandOffers(all, (name) => ran.push(name)))]) };
}

test("the best fit comes first, and equal ones stay in their order", () => {
  const names = ["worktree", "create-pr", "reload", "rename", "cost"];
  expect(fitting(names, "RE", (it) => it)).toEqual(["reload", "rename", "worktree", "create-pr"]);
  expect(fitting(names, "", (it) => it)).toEqual(names);
});

test("a slash at the start of a message lists the commands in groups, and elsewhere it lists nothing", () => {
  const { finder, type } = commands();
  type("/");
  expect(finder.isOpen).toBe(true);
  expect(finder.offers!.rows[0]).toMatchObject({ name: "new", group: "This session" });
  type("/co");
  expect(finder.offers!.rows.every((it) => it.group === undefined)).toBe(true);
  for (const text of ["see /", "/usr/bin", "/a.txt", "/cost now"]) {
    type(text);
    expect(finder.isOpen, text).toBe(false);
  }
});

test("a session offers what it has, with skills, workflows, and MCP prompts apart at the end", () => {
  const { type, finder } = commands([
    slash("cost"), slash("theme"), slash("linear:triage", { kind: "MCP prompt" }), slash("improve", { kind: "Workflow" }),
    slash("tidy", { kind: "Skill" }), slash("tools:lint", { kind: "Command" }), slash("own"),
  ]);
  type("/");
  expect(finder.offers!.rows.map((it) => [it.name, it.group, it.tags?.[0]?.text])).toEqual([
    ["cost", "What happened", undefined], ["own", "Others", undefined], ["tidy", "Skills", "Skill"],
    ["tools:lint", "Skills", "Command"], ["improve", "Workflows", "Workflow"], ["linear:triage", "MCP prompts", "linear"],
  ]);
  const drawings = new Set(["tidy", "improve", "linear:triage"].map((name) => finder.offers!.rows.find((it) => it.name === name)!.drawing!.path));
  expect(drawings.size).toBe(3);
});

test("Return runs a command at once, and Tab writes its name", () => {
  const { ran, finder, type, now } = commands();
  type("/comp");
  expect(finder.press(key("Enter"))).toBe(true);
  expect(ran).toEqual(["compact"]);
  expect(now.text).toBe("");
  type("/comp");
  finder.press(key("Tab"));
  expect(ran).toEqual(["compact"]);
  expect(now.text).toBe("/compact ");
  // It can do nothing without a name.
  type("/ren");
  finder.press(key("Enter"));
  expect(ran).toEqual(["compact"]);
  expect(now.text).toBe("/rename ");
});

test("the arrows go around, and Escape closes the list until something else is typed", () => {
  const { finder, type } = commands([slash("cost"), slash("copy"), slash("config")]);
  type("/co");
  expect(finder.at).toBe(0);
  finder.press(key("ArrowUp"));
  expect(finder.at).toBe(2);
  finder.press(key("ArrowDown"));
  expect(finder.at).toBe(0);
  finder.press(key("Escape"));
  expect(finder.isOpen).toBe(false);
  expect(finder.press(key("Enter"))).toBe(false);
  type("/cos");
  expect(finder.isOpen).toBe(true);
});

test("a name that nothing has says so, and Return is not for the list", () => {
  const { finder, type } = commands();
  type("/nothing");
  expect(finder.isOpen).toBe(true);
  expect(finder.offers!.none).toBe("No command is called that");
  expect(finder.press(key("Enter"))).toBe(false);
});

test("a draft that comes back opens no list", () => {
  const { finder } = commands();
  finder.got("/co");
  expect(finder.isOpen).toBe(false);
});

test("a late answer to older words is dropped, and a later one keeps the row that was gone to", () => {
  const asked: ((offers: Offers) => void)[] = [];
  const { finder, type, names } = field([{
    label: "Files", nameWidth: 148, find: (_, tell) => void asked.push(tell),
    asks: (text, at) => (text.startsWith("@") ? { from: 0, to: at, typed: text.slice(1, at) } : null),
  }]);
  const rows = (...all: string[]) => ({ rows: all.map((name) => ({ id: name, name, drawing: { path: "" } })), none: "" });
  type("@a");
  type("@ab");
  asked[0]!(rows("a"));
  expect(finder.isOpen).toBe(false);
  asked[1]!(rows("ab", "abc"));
  finder.press(key("ArrowDown"));
  asked[1]!(rows("abb", "ab", "abc"));
  expect(names()).toEqual(["abb", "ab", "abc"]);
  expect(finder.offers!.rows[finder.at]!.name).toBe("abc");
});

test("the efforts open on the one that is set, and others are what Servo completes", async () => {
  const set: string[] = [];
  const { finder, type, now } = field([valuesSource({
    efforts: () => ({ levels: ["low", "high"], current: "high" }), setEffort: (it) => set.push(it),
    complete: async (command, typed) => (command === "branch" ? { rows: [{ value: `${typed}ain`, label: "" }] } : null),
  })]);
  type("/effort ");
  expect(finder.offers!.rows.map((it) => [it.name, it.isCurrent])).toEqual([["Low", false], ["High", true]]);
  expect(finder.at).toBe(1);
  finder.press(key("ArrowUp"));
  finder.press(key("Enter"));
  expect(set).toEqual(["low"]);
  type("/branch m");
  await Promise.resolve();
  await Promise.resolve();
  // The typed name may be one that is new, so no row is chosen by itself.
  expect(finder.at).toBe(-1);
  expect(finder.press(key("Enter"))).toBe(false);
  finder.press(key("Tab"));
  finder.press(key("Enter"));
  expect(now.text).toBe("/branch main");
  type("/rename x");
  await Promise.resolve();
  expect(finder.isOpen).toBe(false);
});

test("an @ lists files and agents, and no resources of MCP servers", () => {
  const rows = [
    { value: "review", detail: "Reviews a change", kind: "agent" as const }, { value: "github:repo://", label: "Repository", detail: "github" },
    { value: "github:", detail: "Resources of this MCP server" }, { value: "src/", detail: "" }, { value: "a.rs" },
  ];
  expect(namedOf({ rows, reading: true })).toEqual({ files: ["src/", "a.rs"], agents: [{ name: "review", note: "Reviews a change" }], isReading: true });
});

test("a list has each row once and each group in one piece", () => {
  const row = (id: string, group?: string): Offer => ({ id, name: id, drawing: { path: "" }, ...(group ? { group } : {}) });
  const { finder, type } = field([{
    label: "", nameWidth: 1, asks: () => ({ from: 0, to: 1, typed: "" }),
    find: (_, tell) => tell({ rows: [row("a", "Files"), row("b", "Agents"), row("a", "Files"), row("c", "Files")], none: "" }),
  }]);
  type("@");
  expect(finder.offers!.rows.map((it) => `${it.group} ${it.id}`)).toEqual(["Files a", "Files c", "Agents b"]);
});

test("while only the files of a project are known, its skills stand beside what the app knows itself", () => {
  const found: Servo.SlashState[] = [{ name: "sync-main", summary: "Bring it up to date", kind: "Skill", cancellable: false, echoed: true }];
  const names = (isAll: boolean) => commandOffers(found, () => {}, isAll).map((it) => it.name);
  expect(names(true)).toEqual(["sync-main"]);
  expect(names(false)).toEqual(expect.arrayContaining(["new", "model", "sync-main"]));
});

test("more that is found leaves the chosen row chosen", () => {
  const rows = ["one", "two"];
  const { finder, type } = field([commandsSource(() => rows.map((name) => ({ id: name, name, drawing: { path: "" } })))]);
  type("/");
  finder.move(1);
  rows.unshift("none");
  finder.more();
  expect(finder.offers!.rows[finder.at]!.name).toBe("two");
});

test("Return takes the first row for all that was typed, also while the rows of fewer letters are in view", () => {
  const asked: { typed: string; tell: (offers: Offers) => void }[] = [];
  const source: Source = {
    label: "", nameWidth: 0, asks: (text, at) => (text.startsWith("@") && !text.includes(" ") ? { from: 0, to: at, typed: text } : null),
    find: ({ typed }, tell) => void asked.push({ typed, tell }),
  };
  const rows = (...names: string[]): Offers => ({ rows: names.map((name): Offer => ({ id: name, name, drawing: { path: "" }, put: `@${name} ` })), none: "" });
  const { finder, type, now } = field([source]);
  const fast = () => {
    asked.length = 0;
    type("");
    type("@");
    asked[0]!.tell(rows("claude-code", "notes.md"));
    type("@not");
  };
  for (const name of ["Enter", "Tab"]) {
    fast();
    expect(finder.press(key(name))).toBe(true);
    expect(now.text).toBe("@not");
    asked[1]!.tell(rows("notes.md"));
    expect(now.text).toBe("@notes.md ");
  }
  // More letters after it take it back, and a row that the arrows went to is the one that is meant.
  fast();
  finder.press(key("Enter"));
  type("@note");
  asked[2]!.tell(rows("notes.md"));
  expect(now.text).toBe("@note");
  fast();
  finder.press(key("ArrowDown"));
  finder.press(key("ArrowUp"));
  finder.press(key("Enter"));
  expect(now.text).toBe("@claude-code ");
  // Nothing is called so: the text stays, and the next Return is for the message.
  fast();
  finder.press(key("Enter"));
  asked[1]!.tell(rows());
  expect(now.text).toBe("@not");
  expect(finder.press(key("Enter"))).toBe(false);
  // The list is asked for once more before it came.
  fast();
  finder.press(key("Enter"));
  finder.more();
  asked[2]!.tell(rows("notes.md"));
  expect(now.text).toBe("@notes.md ");
});
