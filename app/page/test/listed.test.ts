import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import { Listed } from "../src/model/listed";
import type { Server } from "../src/model/server";

const skill = (name: string, starts?: Servo.SkillStarts) => ({ name, description: `About\n${name}`, path: `/${name}`, scope: "project", ...(starts ? { starts } : {}) });

test("the files of a folder say which skills, workflows, agents, and programs can be named", async () => {
  const asked: [string, unknown][] = [];
  const answers: Record<string, unknown> = {
    "skills.list": { skills: [skill("sync-main"), skill("mine", "owner"), skill("its-own", "model"), skill("2nd")] },
    "workflows.list": { workflows: [{ name: "experiment-loop", folder: "/w" }, { name: "broken", folder: "/b", trouble: "No steps" }] },
    "agents.list": { agents: [{ name: "reviewer", description: "Reads a diff" }], programs: [{ name: "codex", description: "Your own Codex" }] },
  };
  let changes = 0;
  const ask = async (method: string, params: unknown) => {
    asked.push([method, params]);
    if (!answers[method]) throw new Error("It is gone");
    return structuredClone(answers[method]);
  };
  const listed = new Listed({ ask } as unknown as Server, () => (changes += 1));
  expect(listed.of("/p")).toBeNull();
  const first = listed.read("/p");
  // The project gets one more while the first look is under way, and both who ask then hear of it.
  const late = [listed.read("/p"), listed.read("/p")];
  (answers["skills.list"] as { skills: unknown[] }).skills.push(skill("late"));
  await Promise.all([first, ...late]);
  expect(asked).toHaveLength(6);
  expect(asked.slice(3)).toEqual([["skills.list", { cwd: "/p" }], ["workflows.list", { cwds: ["/p"] }], ["agents.list", { cwd: "/p" }]]);
  expect(listed.of("/p")!.commands.map((it) => [it.kind, it.name, it.summary])).toEqual([
    ["Skill", "sync-main", "About sync-main"], ["Skill", "mine", "About mine"], ["Skill", "late", "About late"], ["Workflow", "experiment-loop", ""],
  ]);
  expect(listed.of("/p")!.agents.map((it) => it.name)).toEqual(["reviewer", "codex"]);
  // What can't be read now was there a moment ago.
  delete answers["skills.list"];
  await listed.read("/p");
  expect(listed.of("/p")!.commands).toHaveLength(4);
  expect(changes).toBe(2);
  // Without a folder there are the owner's own.
  await listed.read(null);
  expect(asked.slice(-3)).toEqual([["skills.list", {}], ["workflows.list", { cwds: [] }], ["agents.list", {}]]);
});
