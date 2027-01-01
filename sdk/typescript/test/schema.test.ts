import assert from "node:assert/strict";
import { test } from "node:test";
import { inspect } from "node:util";

import { z } from "zod";

import {
  Agent,
  InvalidAgentError,
  Mcp,
  Memory,
  type RunResult,
  SearchService,
  subtool,
  tool,
  Web,
} from "../src/index.ts";
import { together, wireReply } from "../src/options.ts";
import { check, type JsonSchema, jsonSchemaOf, plain, strict, withoutNulls } from "../src/schema.ts";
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

test("an answer is read back whatever its shape is made of", async () => {
  const One = z.object({ kind: z.literal("one"), note: z.string().optional() });
  const Two = z.object({ kind: z.literal("two"), note: z.string().optional(), more: z.null() });
  const one = { kind: "one", note: null };
  const two = { kind: "two", note: null, more: null };
  const [oneRead, twoRead] = [{ kind: "one" }, { kind: "two", more: null }];
  const cases: [z.ZodType, unknown, unknown][] = [
    [z.object({ all: z.array(One).nullable() }), { all: [one] }, { all: [oneRead] }],
    [z.object({ all: z.union([z.string(), z.array(One)]) }), { all: [one] }, { all: [oneRead] }],
    [
      z.object({ it: z.discriminatedUnion("kind", [One, Two]).nullable() }),
      { it: two },
      { it: twoRead },
    ],
    [z.object({ all: z.union([z.array(One), z.array(Two)]) }), { all: [two] }, { all: [twoRead] }],
    [z.object({ it: z.tuple([One, Two]) }), { it: [one, two] }, { it: [oneRead, twoRead] }],
    [z.object({ by: z.record(z.string(), One) }), { by: { a: one } }, { by: { a: oneRead } }],
  ];
  for (const [schema, answer, read] of cases) {
    const json = plain(jsonSchemaOf(schema as never, "the answer"));
    assert.deepEqual(withoutNulls(answer, json), read);
    assert.deepEqual(await check(schema as never, withoutNulls(answer, json)), { value: read });
  }
});

test("the fields of one object are brought to one place, so that none forbids the others", () => {
  const text = { type: "string" };
  const field = (name: string) => ({ properties: { [name]: text }, required: [name] });
  const names = (schema: any) => Object.keys(schema.properties).sort();
  const choice = strict(plain({ type: "object", ...field("id"), anyOf: [field("a"), field("b")] })) as any;
  assert.deepEqual(choice.anyOf.map(names), [["a", "id"], ["b", "id"]]);
  assert.equal(choice.properties, undefined);
  const $defs = { a: { type: "object", ...field("a") } };
  const all = strict(plain({ allOf: [{ $ref: "#/$defs/a" }, field("b")], $defs })) as any;
  assert.deepEqual([names(all), all.allOf], [["a", "b"], undefined]);
  // One that has itself in it comes to an end.
  plain({ $ref: "#/$defs/a", ...field("x"), $defs: { a: { $ref: "#/$defs/a", ...field("a") } } });
});

test("a limit that is none is refused, and two keys are", async () => {
  const agent = new Agent({ name: "x", model: "a/b", apiKey: "SECRET", servo: "/no/servo" });
  for (const limits of [{ requests: Number.NaN }, { timeMs: -1 }, { tokens: Infinity }]) {
    await assert.rejects(agent.with({ limits }).run("hi"), /no whole number/);
    const below = new Agent({ name: "y", about: "Y.", instructions: "Y.", limits });
    await assert.rejects(agent.with({ agents: [below] }).run("hi"), /no whole number/);
  }
  await assert.rejects(agent.with({ apiKeyEnv: "NO_SUCH_KEY" }).run("hi"), /NO_SUCH_KEY/);
  const two = new Agent({ name: "x", model: "a/b", apiKey: "k", apiKeyEnv: "K" });
  await assert.rejects(two.run("hi"), /both/);
  class Seen {
    toolBefore() {}
  }
  const below = new Agent({ name: "y", about: "Y.", instructions: "Y.", hooks: new Seen() });
  await assert.rejects(agent.with({ agents: [below] }).run("hi"), /hooks of its own/);
});

test("no key is shown where one of these is written to a log", () => {
  const search = SearchService.exa("SECRET");
  const server = Mcp.http("shop", "https://shop.example", { headers: { Authorization: "SECRET" } });
  const tools = [new Web({ search }), server];
  const agent = new Agent({ name: "x", model: "a/b", apiKey: "SECRET", tools });
  for (const one of [agent, search, ...tools]) {
    assert.doesNotMatch(inspect(one, { depth: 9 }) + JSON.stringify(one), /SECRET/);
  }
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
