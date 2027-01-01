import assert from "node:assert/strict";
import { chmodSync, existsSync, mkdtempSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { setTimeout as wait } from "node:timers/promises";

import { Agent, NoServoError, SessionGoneError, WrongServoError } from "../src/index.ts";
import { Program } from "../src/program.ts";
import { makeHome } from "../src/servo.ts";
import { VERSION } from "../src/version.ts";

const place = mkdtempSync(join(tmpdir(), "servo-agent-sdk-test-"));

/** A program in the place of `servo` that does `body` with each message, as `said`. */
function played(name: string, body: string): string {
  const path = join(place, name);
  const code = `#!${process.execPath}
    const { createInterface } = require("node:readline");
    const say = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
    const pieces = [];
    createInterface({ input: process.stdin }).on("line", (line) => {
      const said = JSON.parse(line);
      ${body}
    });`;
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
