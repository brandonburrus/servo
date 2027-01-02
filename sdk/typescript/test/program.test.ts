import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmodSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as wait } from "node:timers/promises";

import {
  Agent,
  type AgentOptions,
  InterruptedError,
  NoServoError,
  SessionGoneError,
  WrongServoError,
} from "../src/index.ts";
import { Program } from "../src/program.ts";
import { makeHome } from "../src/servo.ts";
import { VERSION } from "../src/version.ts";

const place = mkdtempSync(join(tmpdir(), "servo-agent-sdk-test-"));

/** A program in the place of `servo` that does `body` with each message, as `said`. */
function played(name: string, body: string): string {
  const path = join(place, name);
  const code = `#!${process.execPath}
    const say = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
    const pieces = [];
    let rest = "";
    // By hand: a line of \`readline\` also ends at U+2028.
    process.stdin.setEncoding("utf8").on("data", (data) => {
      const lines = (rest + data).split("\\n");
      rest = lines.pop();
      for (const line of lines) take(JSON.parse(line));
    });
    const take = (said) => {
      ${body}
    };`;
  writeFileSync(path, code);
  chmodSync(path, 0o755);
  return path;
}

const HELLO = `if (said.method === "hello") say({ id: said.id, result: { version: "${VERSION}" } });`;

/** Gives back what it is told, in one piece or in many. */
const ECHO = `${HELLO}
  if (said.method === "echo") say({ id: said.id, result: said.params });
  if (said.method === "piece") {
    pieces.push(said.params.data);
    if (said.params.last) {
      const whole = JSON.parse(pieces.join(""));
      const text = JSON.stringify({ id: whole.id, result: { ...whole.params, pieces: pieces.length } });
      const half = text.length >> 1;
      say({ method: "piece", params: { id: 7, data: text.slice(0, half) } });
      say({ method: "piece", params: { id: 7, data: text.slice(half), last: true } });
    }
  }
  if (said.method === "die") { console.error("out of paper"); process.exit(3); }`;

test("the version is the same everywhere", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  assert.equal(JSON.parse(read("../package.json")).version, VERSION);
  assert.ok(read("../../../Cargo.toml").includes(`version = "${VERSION}"`));
});

test("a message arrives whole, whatever is in it and however long it is", async () => {
  const program = await Program.start(played("echo", ECHO), makeHome(undefined), undefined);
  const odd = "a\u2028b\nc\u0085d";
  assert.deepEqual(await program.call("echo", { odd }), { odd });
  const long = "ü€😀".repeat(100_000);
  const { text, pieces } = await program.call("echo", { text: long });
  assert.ok(text === long);
  assert.equal(pieces, 4);
  await program.end();
  assert.equal(existsSync(program.home.path), false);
});

test("what it said last is in the error of each call that it does not answer", async () => {
  const program = await Program.start(played("dying", ECHO), makeHome(undefined), undefined);
  const calls = [program.call("nothing"), program.call("die")];
  for (const result of await Promise.allSettled(calls)) {
    assert.ok(result.status === "rejected" && result.reason instanceof SessionGoneError);
    assert.match(result.reason.message, /out of paper/);
  }
  await assert.rejects(program.call("echo"), SessionGoneError);
  await program.end();
});

test("another version, a program that ends, and one that is not there are said", async () => {
  const old = `say({ id: said.id, result: { version: "0.1.0" } });`;
  const agent = (servo: string) => new Agent({ name: "x", model: "a/b", apiKey: "k", servo });
  await assert.rejects(agent(played("old", old)).run("hi"), WrongServoError);
  await assert.rejects(agent(played("ends", "process.exit(1)")).run("hi"), NoServoError);
  await assert.rejects(agent(join(place, "missing")).run("hi"), NoServoError);
  await assert.rejects(agent("no-such-servo").run("hi"), /no no-such-servo on the PATH/);
});

test("an agent that nobody has any more ends its servo", async () => {
  const pid = join(place, "pid");
  const body = `require("node:fs").writeFileSync(${JSON.stringify(pid)}, String(process.pid)); ${HELLO}
    if (said.method === "sessions.open") say({ id: said.id, result: { needs: { kind: "trust" } } });`;
  const servo = played("unused", body);
  await (async () => {
    const agent = new Agent({ name: "x", model: "a/b", apiKey: "k", servo });
    await assert.rejects(agent.run("hi"));
  })();
  const isRunning = () => {
    try {
      return process.kill(Number(readFileSync(pid, "utf8")), 0);
    } catch {
      return false;
    }
  };
  assert.ok(isRunning());
  for (let tries = 0; tries < 50 && isRunning(); tries++) {
    globalThis.gc?.();
    await wait(50);
  }
  assert.equal(isRunning(), false);
});

/** A `servo` with a session that answers each message with what it says, once it is told to. */
const SESSION = `${HELLO}
  const { method, id, params } = said;
  const event = (event) =>
    say({ method: "session.event", params: { handle: "h", params: { type: "event", event } } });
  const ended = (reason) => event({ type: "run.ended", reason });
  if (method === "sessions.open") say({ id, result: { opened: { handle: "h", id: "s" } } });
  else if (method === "session.interrupt") { say({ id, result: {} }); ended("interrupted"); }
  else if (method === "session.send") {
    const { text } = params.params;
    say({ id, result: {} });
    if (text === "ask") event({ type: "question.requested", question_id: "q", question: "?", choices: ["a"] });
    else if (text !== "wait") {
      event({ type: "model.response", blocks: [{ type: "text", text }] });
      ended("completed");
    }
  } else if (method === "session.answer") {
    if (params.params.reply !== "unavailable") say({ id, error: { code: 1, message: "not one of them" } });
    else { say({ id, result: {} }); ended("completed"); }
  } else if (method === "session.spending") process.exit(0);
  else if (method !== "hello") say({ id, result: {} });`;

function talking(name: string, more: Partial<AgentOptions> = {}): Agent {
  const body = SESSION.replace('process.exit(0)', "say({ id, result: {} })");
  return new Agent({ name: "x", model: "a/b", apiKey: "k", servo: played(name, body), ...more });
}

test("an interrupt reaches a run that is not sent yet, and an abort one that waits", async () => {
  const session = await talking("interrupted").session();
  const first = session.run("wait");
  await session.interrupt();
  await assert.rejects(first, InterruptedError);

  const running = session.stream("wait");
  const waits = session.run("never", { signal: AbortSignal.timeout(50) });
  const after = session.run("after");
  await assert.rejects(waits, InterruptedError);
  running.interrupt();
  await assert.rejects(running.result(), InterruptedError);
  assert.equal((await after).output, "after");
});

test("an abort does not wait for a servo that starts", async () => {
  const agent = new Agent({ name: "x", model: "a/b", apiKey: "k", servo: played("slow", `setTimeout(() => { ${HELLO} }, 1_000);`) });
  await assert.rejects(agent.run("hi", { signal: AbortSignal.timeout(200) }), InterruptedError);
  await agent.close();
});

test("an answer that the question does not take is taken back, so that nothing waits", async () => {
  const agent = talking("asking", { onQuestion: () => "something else" });
  await agent.run("ask", { signal: AbortSignal.timeout(5_000) });
});

test("an answer that is there is given, also when servo ends before it is counted", async () => {
  const servo = played("leaving", SESSION);
  const agent = new Agent({ name: "x", model: "a/b", apiKey: "k", servo });
  assert.equal((await agent.run("the answer")).output, "the answer");
});

test("a program that cannot be started is an error and no crash", () => {
  const code = `
    import { Agent, NoServoError } from ${JSON.stringify(new URL("../src/index.ts", import.meta.url).href)};
    import { openSync } from "node:fs";
    const agent = new Agent({ name: "x", model: "a/b", apiKey: "k", servo: ${JSON.stringify(place)} + "/echo" });
    try { while (true) openSync("/dev/null"); } catch {}
    const error = await agent.run("hi").catch((error) => error);
    if (!(error instanceof NoServoError)) throw error;`;
  const limited = `ulimit -n 64; exec "$0" --input-type=module -e "$1"`;
  const ran = spawnSync("/bin/sh", ["-c", limited, process.execPath, code], { encoding: "utf8" });
  assert.equal(ran.status, 0, ran.stderr);
});
