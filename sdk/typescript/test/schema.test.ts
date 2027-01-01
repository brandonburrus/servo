import assert from "node:assert/strict";
import { test } from "node:test";

import { z } from "zod";

import { Agent, InvalidAgentError, Memory, type RunResult, subtool, tool } from "../src/index.ts";
import { together, wireReply } from "../src/options.ts";
import { check, type JsonSchema, jsonSchemaOf, strict, withoutNulls } from "../src/schema.ts";
import { runTool } from "../src/tool.ts";

const Triage = z.object({
  urgent: z.boolean(),
  score: z.number().int().min(1).describe("How bad it is.").optional(),
  summary: z.string(),
});

const call = { context: undefined, signal: new AbortController().signal };

test("a schema is written so that every provider takes it, and its answer is read back", () => {
  const schema = jsonSchemaOf(Triage, "the answer");
  const { properties, required, additionalProperties } = strict(schema) as any;
  assert.deepEqual(required, ["urgent", "score", "summary"]);
  assert.equal(additionalProperties, false);
  assert.equal(JSON.stringify(properties.score).includes('"minimum"'), false);
  assert.match(JSON.stringify(properties.score), /How bad it is\..*null/s);
  const answer = { urgent: true, score: null, summary: "The brakes fail." };
  assert.deepEqual(withoutNulls(answer, schema), { urgent: true, summary: "The brakes fail." });
});

test("a null that the schema has stays, also behind a reference", () => {
  const schema: JsonSchema = {
    type: "object",
    properties: { next: { $ref: "#/$defs/next" }, left: { type: "string" } },
    required: ["next"],
    $defs: { next: { type: ["object", "null"], properties: { left: { type: "string" } } } },
  };
  assert.deepEqual(withoutNulls({ next: null, left: null }, schema), { next: null });
  assert.deepEqual(withoutNulls({ next: { left: null } }, schema), { next: {} });
});

test("a library checks what the schema cannot say", async () => {
  assert.deepEqual(await check(Triage, { urgent: true, summary: "x", score: 2 }), {
    value: { urgent: true, summary: "x", score: 2 },
  });
  const wrong = await check(Triage, { urgent: true, summary: "x", score: 0 });
  assert.ok("errors" in wrong);
  assert.equal(wrong.errors[0]?.path, "score");
});

test("a tool gets what its schema makes of the arguments", async () => {
  const buy = tool({
    name: "shop",
    about: "Buy.",
    asks: true,
    subtools: {
      buy: subtool({
        about: "Buy some.",
        input: z.object({ count: z.number().max(3).default(1) }),
        run: ({ count }) => count + 1,
      }),
    },
  });
  assert.equal(buy.told.subtools?.[0]?.asks, true);
  const run = (args: Record<string, unknown>) =>
    runTool([buy], { command: "shop", subcommand: "buy", arguments: args }, call);
  assert.deepEqual(await run({}), { text: "2" });
  const wrong = await run({ count: 9 });
  assert.equal(wrong.is_error, true);
  assert.match(wrong.text, /count: /);
});

test("a schema that cannot be written down is an error that names the tool", () => {
  const made = () => tool({ name: "x1", about: "X.", input: z.object({ at: z.date() }), run() {} });
  assert.throws(made, (error) => error instanceof InvalidAgentError && /x1/.test(error.message));
});

test("the notes of a user need to know whose they are", () => {
  for (const id of ["", undefined as unknown as string]) {
    assert.throws(() => Memory.forUser(id), InvalidAgentError);
  }
});

test("an answer is given as the question has room for it", () => {
  const colors = ["red", "blue"];
  assert.deepEqual(wireReply("red", colors, false), { answered_choices: { choices: ["red"] } });
  assert.deepEqual(wireReply(colors, colors, false), {
    answered_choices: { choices: [], context: "red, blue" },
  });
  assert.deepEqual(wireReply(colors, colors, true), { answered_choices: { choices: colors } });
  assert.deepEqual(wireReply("56 cm", [], false), { answered: "56 cm" });
  assert.equal(wireReply(" ", [], false), "declined");
  assert.equal(together(["unavailable", "declined"]), "declined");
  assert.deepEqual(together(["declined", { answered: "x" }]), {
    answered_steps: [null, { answered: "x" }],
  });
});

/** Only has to compile. */
export async function types(agent: Agent) {
  const triage = await agent.run("x", { output: Triage });
  const typed: RunResult<{ urgent: boolean; summary: string; score?: number | undefined }> = triage;
  const plain: RunResult<string> = await agent.run("x");
  const json = await agent.run<{ a: number }>("x", { output: { type: "object" } });
  const a: number = json.output.a;
  tool({ name: "x1", about: "X.", input: z.object({ id: z.string() }), run: ({ id }) => id.trim() });
  // @ts-expect-error: a tool is made with `tool`.
  agent.with({ tools: [{ name: "x1" }] });
  // @ts-expect-error: it has no such argument.
  tool({ name: "x1", about: "X.", input: z.object({ id: z.string() }), run: ({ no }) => no });
  return [typed, plain, a];
}
