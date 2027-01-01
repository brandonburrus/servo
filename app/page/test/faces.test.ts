import type * as Servo from "servo-protocol";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { Faces } from "../src/model/faces";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

/** Pictures whose answers wait until the test gives them. */
function some() {
  const asked: { login: string; answer: (it: Servo.Face) => void; fail: (why: Error) => void }[] = [];
  const faces = new Faces((login) => new Promise((answer, fail) => asked.push({ login, answer, fail })));
  return { asked, faces, told: () => vi.advanceTimersByTimeAsync(0) };
}
const PNG = { data_b64: "iVBORw0KGgo=", media_type: "image/png" };

test("a picture is asked for once, and isn't known until then", async () => {
  const { asked, faces, told } = some();
  faces.want("mara");
  faces.want("mara");
  expect([asked.length, faces.of("mara")]).toEqual([1, undefined]);
  asked[0]!.answer(PNG);
  await told();
  expect(faces.of("mara")).toMatch(/^blob:/);
  vi.setSystemTime(Date.now() + 3_600_000);
  faces.want("mara");
  expect(asked.length).toBe(1);
});

test("who has none is asked about again after a minute, and keeps the letter meanwhile", async () => {
  const { asked, faces, told } = some();
  faces.want("sam");
  asked[0]!.fail(new Error("no such method"));
  await told();
  faces.want("sam");
  expect([asked.length, faces.of("sam")]).toEqual([1, null]);
  vi.setSystemTime(Date.now() + 60_000);
  faces.want("sam");
  expect([asked.length, faces.of("sam")]).toEqual([2, null]);
  asked[1]!.answer(PNG);
  await told();
  expect(faces.of("sam")).toMatch(/^blob:/);
  faces.isBroken("sam");
  expect(faces.of("sam")).toBe(null);
});

test("a few are asked for at a time, and none that was forgotten is taken", async () => {
  const { asked, faces, told } = some();
  for (let n = 0; n < 8; n += 1) faces.want(`p${n}`);
  expect(asked.length).toBe(6);
  asked[0]!.answer({});
  await told();
  expect(asked.map((it) => it.login)).toEqual(["p0", "p1", "p2", "p3", "p4", "p5", "p6"]);
  faces.forget();
  asked[1]!.answer(PNG);
  await told();
  expect([faces.of("p0"), faces.of("p1"), asked.length]).toEqual([undefined, undefined, 7]);
});
