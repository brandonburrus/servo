import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { beganBy, handedOff, leadOf, skillsSaid, widgetOf } from "../src/model/began";

const GOAL: Servo.CommandFacts = {
  kind: "goal", goal: "the tests pass", check: "cargo test", state: "working", turns: 3, most_turns: 25, cost_micros: 420_000, most_cost_micros: 10_000_000,
};
const goal = (more: Partial<Servo.GoalFacts>) => beganBy("/goal the tests pass", { ...GOAL, ...more })!;

test("a goal says how it stands, and how much of its limits it used", () => {
  const now = goal({});
  expect(now).toMatchObject({ title: "Goal", command: "/goal", words: "The tests pass", side: "Working", isGood: false, used: { turns: "Turn 3 of 25", cost: "$0.42 of $10" } });
  expect(now.lines).toEqual([{ icon: "terminal", text: "cargo test", isCode: true, isGood: false, end: "Not yet" }]);
  expect(now.used!.part).toBeCloseTo(0.12);
  // What is nearer to its end counts.
  expect(goal({ cost_micros: 9_000_000 }).used!.part).toBeCloseTo(0.9);
  expect(goal({ state: "met", checked: true, turns: 1, cost_micros: 1_180_000 })).toMatchObject({ side: "Met", isGood: true, used: { part: 1, turns: "1 turn", cost: "$1.18" }, lines: [{ end: "Passed" }] });
  expect(goal({ state: "ended", turns: 25 })).toMatchObject({ side: "Ended", isGood: false, used: { turns: "25 turns" } });
  // What a newer Servo says is left out.
  expect(goal({ state: "dreaming" as Servo.GoalState }).side).toBeUndefined();
  // It has only its words until Servo has it.
  const sent = beganBy("/goal src/a.rs is short")!;
  expect(sent.words).toBe("src/a.rs is short");
  expect(sent.used).toBeUndefined();
});

test("a critic says what it reads", () => {
  const facts: Servo.CommandFacts = { kind: "critic", model: "a/b", agent: "c", answer: true, files: 1, added: 2, removed: 0 };
  expect(beganBy("/critic", facts)).toMatchObject({ model: "a/b", words: "", lines: [{ text: "The last answer" }, { text: "1 changed file", counts: [2, 0] }] });
  expect(beganBy("/critic is it safe?", facts)).toMatchObject({ words: "Is it safe?", lines: [] });
});

test("auto-merge says what it looks after, and who merges", () => {
  const facts: Servo.CommandFacts = { kind: "auto_merge", pulls: [89], ci: true, comments: false, conflicts: true, merges: "asks" };
  expect(beganBy("/auto-merge", facts)).toMatchObject({ side: "#89", pull: 89, ticks: ["Failed checks", "Conflicts"], note: "Asks you before it merges" });
  const several = beganBy("/auto-merge", { ...facts, pulls: [89, 90], merges: "unheard" as Servo.WhoMerges })!;
  expect([several.side, several.pull, several.note]).toEqual(["#89, #90", undefined, undefined]);
  expect(beganBy("/auto-merge", { ...facts, pulls: [] })).toMatchObject({ note: "Opens the pull request first. Asks you before it merges" });
});

test("a workflow shows what it was given, and a widget what it is to be", () => {
  const facts: Servo.CommandFacts = { kind: "workflow", workflow: "convert", steps: 1, inputs: [{ name: "to-folder", value: "src/a" }] };
  expect(beganBy("/convert to-folder=src/a", facts)).toMatchObject({ title: "Workflow: Convert", command: "/convert", side: "1 step", values: [["To folder", "src/a"]] });
  expect(beganBy("/widgets new a clock")).toMatchObject({ title: "New Widget", command: "/widgets new", words: "A clock", isWidget: true });
  expect(handedOff("the refund page").words).toBe("The refund page");
});

test("other messages are no cards", () => {
  for (const it of ["Hello", "/widgets", "/widgets newer", "/goal", "/critic", "/release-notes for 2.40", " /goal x", "/etc/hosts is wrong"]) expect(beganBy(it), it).toBeNull();
  expect(beganBy("/later x", { kind: "later" } as unknown as Servo.CommandFacts)).toBeNull();
});

test("a skill, a prompt, and an agent have a card with a name that can be read", () => {
  const commands = [{ name: "release-notes", kind: "Skill" }, { name: "linear:triage", kind: "MCP prompt" }, { name: "team:notes", kind: "Command" }, { name: "agents" }] as Servo.SlashState[];
  const card = (text: string, skills?: string[]) => {
    const it = beganBy(text, null, { commands, skills });
    return it && [it.title, it.side, it.words, it.command];
  };
  expect(card("/release-notes for 2.40")).toEqual(["Skill: Release Notes", undefined, "For 2.40", "/release-notes"]);
  expect(card("/release-notes")).toEqual(["Skill: Release Notes", undefined, "", "/release-notes"]);
  expect(card("/team-tools:e2e-tests src/a.rs", ["team-tools:e2e-tests"])).toEqual(["Skill: E2E Tests", "Team Tools", "src/a.rs", "/team-tools:e2e-tests"]);
  expect(card("/linear:triage the bugs")).toEqual(["Prompt: Triage", "Linear", "The bugs", "/linear:triage"]);
  expect(card("/agents start @code-reviewer a test")).toEqual(["Agent: Code Reviewer", undefined, "A test", "/agents start @code-reviewer"]);
  expect(card("/agents start a test")).toEqual(["Agent", undefined, "A test", "/agents start"]);
  for (const it of ["/team:notes x", "/unknown x", "/agents", "/agents start", "Hello /release-notes", "/release-notes.md is old"]) expect(card(it), it).toBeNull();
});

test("skills that are named together are in one title, and one further on is part of the sentence", () => {
  const commands = [{ name: "create-pr", kind: "Skill" }, { name: "deploy-docs", kind: "Skill", aliases: ["docs"] }, { name: "critic" }] as Servo.SlashState[];
  const card = (text: string, skills?: string[]) => {
    const it = beganBy(text, null, { commands, skills });
    return it && [it.title, it.words, it.command];
  };
  expect(card("/create-pr /deploy-docs for 2.40")).toEqual(["Skills: Create PR, Deploy Docs", "For 2.40", "/create-pr /deploy-docs"]);
  expect(card("/create-pr  /docs", ["create-pr", "deploy-docs"])).toEqual(["Skills: Create PR, Docs", "", "/create-pr /docs"]);
  expect(card("/create-pr and then /deploy-docs")).toEqual(["Skill: Create PR", "And then /deploy-docs", "/create-pr"]);
  expect(card("/create-pr /deploy-docs, both")).toEqual(["Skill: Create PR", "/deploy-docs, both", "/create-pr"]);
  // Servo loaded only the first one.
  expect(card("/create-pr /deploy-docs", ["create-pr"])).toEqual(["Skill: Create PR", "/deploy-docs", "/create-pr"]);
  const said = (text: string, skills?: string[]) => skillsSaid(text, { commands, skills }).map((it) => text.slice(it.from, it.to));
  expect(said("Run /create-pr, then /DOCS. Not /critic, src/create-pr or /create-pr/a")).toEqual(["/create-pr", "/DOCS"]);
  expect(said("Run /create-pr and /deploy-docs", ["deploy-docs"])).toEqual(["/deploy-docs"]);
});

test("a message shows the command that it begins with", () => {
  const known = [{ name: "linear:triage", kind: "MCP prompt" }, { name: "team:notes", kind: "Command" }, { name: "convert", kind: "Workflow" }, { name: "agents" }] as Servo.SlashState[];
  const said = (text: string, skills?: string[]) => {
    const it = leadOf(text, known, skills);
    return it && [text.slice(0, it.length), it.tone, it.drawing.isSolid];
  };
  expect(said("/release-notes for 2.40")).toEqual(["/release-notes", null, false]);
  expect(said("/linear:triage the bugs")).toEqual(["/linear:triage", null, true]);
  expect(said("/other:prompt x")).toEqual(["/other:prompt", null, true]);
  expect(said("/other:skill x", ["other:skill"])).toEqual(["/other:skill", null, false]);
  expect(said("/team:notes x")).toEqual(["/team:notes", null, false]);
  expect(said("/agents start @tester a test")).toEqual(["/agents start", null, false]);
  expect(said("/critic")).toEqual(["/critic", "c8", false]);
  expect(said("/convert from=a")).toEqual(["/convert", "flow", false]);
  for (const it of ["Hello", "/etc/hosts is wrong", "/ x", "/2 x", "and /critic"]) expect(said(it), it).toBeNull();
});

test("a widget belongs to the newest message that asked for one", () => {
  let order = 0;
  const block = (it: object) => ({ order: (order += 1), block: it as Servo.Block });
  const asks = (name: string, outcome = "answered") => block({ kind: "question", title: `Turn on ${name}?`, outcome });
  const wants = () => block({ kind: "user", message: "/widgets new a clock" });
  const blocks = [wants(), block({ kind: "reply" }), asks("clock", "cancelled"), asks("clock"), wants(), block({ kind: "user", message: "Smaller" }), asks("time"), wants()];
  expect([1, 5, 8].map((it) => widgetOf(blocks, it))).toEqual(["clock", "time", null]);
});
