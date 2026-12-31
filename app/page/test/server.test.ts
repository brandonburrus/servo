import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { Host } from "../src/model/host";
import { type Listener, Server, within } from "../src/model/server";

interface Sent { id?: number; method: string }

/** A Servo that answers `hello`, and other calls while it is not `isStuck`. */
class Played {
  starts = 0;
  kills = 0;
  closes = 0;
  isStuck = false;
  isGreeted = false;
  protocol = 1;
  sent: Sent[] = [];
  heard: (lines: string[]) => void = () => {};
  over: (said: string) => void = () => {};
  constructor(readonly triesAgain?: boolean) {}
  async start(heard: Played["heard"], over: Played["over"]) {
    Object.assign(this, { heard, over });
    this.starts += 1;
    this.isGreeted = false;
  }
  send(line: string) {
    const it = JSON.parse(line) as Sent;
    this.sent.push(it);
    const isFirst = !this.isGreeted;
    this.isGreeted = true;
    if (it.id === undefined || (this.isStuck && !(it.method === "hello" && isFirst))) return;
    this.tells({ id: it.id, ...(it.method === "hello" && !isFirst ? { error: { code: 1, message: "hello was said already" } } : { result: { protocol: this.protocol, version: "9" } }) });
  }
  tells = (...all: object[]) => queueMicrotask(() => this.heard(all.map((it) => JSON.stringify(it))));
  async close() {
    this.closes += 1;
  }
  kill() {
    this.kills += 1;
  }
}

const begin = async (played: Played, more: Partial<Listener> = {}) => {
  const server = new Server(played as unknown as Host);
  server.listener = { isReady() {}, told() {}, asked: () => false, lost() {}, ...more };
  await server.start();
  await vi.advanceTimersByTimeAsync(0);
  return server;
};

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

test("one that answers nothing any more is started again, and what waited is told so", async () => {
  const played = new Played();
  const server = await begin(played);
  await vi.advanceTimersByTimeAsync(60_000);
  expect([server.state.is, played.starts, played.sent.length]).toEqual(["ready", 1, 1]);

  // A call may take long, as long as Servo still answers another.
  const then = vi.fn();
  played.send = ((send) => (line: string) => (line.includes("doctor") ? undefined : send.call(played, line)))(played.send);
  server.call("doctor", {}, then);
  await vi.advanceTimersByTimeAsync(60_000);
  expect([then.mock.calls.length, played.kills]).toEqual([0, 0]);

  played.isStuck = true;
  await vi.advanceTimersByTimeAsync(20_000);
  expect(then.mock.calls[0]![0]).toMatchObject({ code: "gone" });
  expect([played.kills, played.starts, server.state.is]).toEqual([1, 2, "ready"]);
});

test("time that the computer slept is not silence", async () => {
  const played = new Played();
  const server = await begin(played);
  played.isStuck = true;
  server.call("doctor", {}, () => {});
  await vi.advanceTimersByTimeAsync(9000);
  vi.setSystemTime(Date.now() + 3_600_000);
  await vi.advanceTimersByTimeAsync(3000);
  expect(played.kills).toBe(0);
});

test("a message that can't be dealt with doesn't take the others along", async () => {
  const said = vi.spyOn(console, "error").mockImplementation(() => {});
  const played = new Played();
  const told: string[] = [];
  const server = await begin(played, {
    told: (method) => {
      if (method === "odd") throw new Error("odd");
      told.push(method);
    },
    asked: () => {
      throw new Error("odd too");
    },
  });
  const then = vi.fn();
  played.send = (line) => void played.sent.push(JSON.parse(line));
  server.call("doctor", {}, then);
  const { id } = played.sent.at(-1)!;
  played.tells({ method: "odd" }, { method: "even" }, { id: 7, method: "asks" }, { id, result: { fine: true } }, { method: "odd" });
  await vi.advanceTimersByTimeAsync(0);
  expect([told, then.mock.calls]).toEqual([["even"], [[{ fine: true }]]]);
  expect(played.sent.at(-1)).toMatchObject({ id: 7, error: { message: "Odd too" } });
  expect(said).toHaveBeenCalledTimes(1);
  said.mockRestore();
});

test("a Servo of another protocol is let go, and not offered again", async () => {
  const played = new Played();
  played.protocol = 2;
  const server = await begin(played);
  expect(server.state).toMatchObject({ is: "failed", isOther: true });
  expect(played.closes).toBe(1);
  played.over("");
  await vi.advanceTimersByTimeAsync(20_000);
  expect([server.state.is, played.starts]).toEqual(["failed", 1]);
  await expect(server.ask("doctor", {})).rejects.toMatchObject({ code: "gone" });
});

test("a connection that tries by itself is never given up", async () => {
  const [one, two] = [new Played(), new Played(true)];
  for (const played of [one, two]) {
    const server = await begin(played);
    for (let n = 0; n < 6; n += 1) {
      played.over("");
      await vi.advanceTimersByTimeAsync(0);
    }
    expect(server.state.is).toBe(played.triesAgain ? "ready" : "failed");
  }
});

test("leaving doesn't wait for one that hangs", async () => {
  const played = new Played();
  const server = await begin(played);
  played.close = () => new Promise(() => {});
  const left = vi.fn();
  void server.leave().then(left);
  await vi.advanceTimersByTimeAsync(5000);
  expect(left).toHaveBeenCalled();
  await expect(within(10, Promise.reject(new Error("no")))).rejects.toThrow("no");
});
