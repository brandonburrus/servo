import type * as Servo from "servo-protocol";
import { expect, test } from "vitest";
import type { Conversation } from "../src/model/conversation";
import { Merging } from "../src/model/merging";
import { Problem, type Server } from "../src/model/server";
import type { Asks } from "../src/model/undo";

const usual = { ci: true, comments: true, conflicts: true, merge: "ask", reply: true, resolve: true } as const;
const own = (number: number, on?: Servo.AutoMergeSettings) => ({ number, state: "open", title: `Pull ${number}`, url: "u", ...(on ? { on: { settings: on } } : {}) }) as Servo.AutoMergePull;

/** A session with what Servo says of auto-merge, and what was asked of it. */
function session(answers: Partial<Record<string, (params: never) => unknown>> = {}) {
  const asked: [method: string, params: unknown][] = [];
  const [shown, failed]: [number[], string[]] = [[], []];
  const at = {
    merge: { pulls: [own(3)] } as Servo.AutoMergeStatus, isWorking: false,
    mergeOf: (number: number) => at.merge.pulls.find((it) => it.number === number) ?? null,
    readMerge: async () => {}, repository: { readBranches: () => {}, readOpen: () => {} },
  };
  const ask = async (method: string, params: unknown) => {
    asked.push([method, params]);
    return answers[method]?.(params as never) ?? {};
  };
  const it = new Merging(at as unknown as Conversation, {
    asks: { ask } as unknown as Asks, server: () => ({ ask }) as unknown as Server, shows: (number) => shown.push(number),
    fails: (error) => failed.push((error as Error).message), settingsChanged: () => {},
  });
  /** Servo says something new. */
  const says = (merge: Partial<Servo.AutoMergeStatus>, isWorking = at.isWorking) => {
    Object.assign(at.merge, merge);
    at.isWorking = isWorking;
    it.looks();
  };
  return { at, it, asked, shown, failed, says };
}

test("a pull request is being created until it is there, and then its page is shown", async () => {
  const { it, asked, shown, says } = session();
  it.put((one) => (one.isDraft = true));
  const made = it.make();
  expect(it.isMaking).toBe(true);
  // A second click asks for nothing.
  void it.make();
  says({ opening: true });
  await made;
  expect(asked).toEqual([["auto_merge.open", { draft: true }]]);
  // The turn has still to begin.
  expect(it.isMaking).toBe(true);
  says({}, true);
  says({ opening: false, pulls: [own(3), own(4)] });
  expect([it.isMaking, it.made?.number, shown]).toEqual([false, 4, [4]]);
  // It is shown once.
  says({}, false);
  expect(shown).toEqual([4]);
});

test("a turn that ends without one gives the button back, and one that comes later is not shown", async () => {
  const { it, shown, says } = session();
  const made = it.make();
  says({ opening: true });
  await made;
  says({}, true);
  says({}, false);
  expect(it.isMaking).toBe(false);
  says({ opening: false, pulls: [own(3), own(4)] });
  expect(shown).toEqual([]);
});

test("a request that Servo refuses says why", async () => {
  const { it, failed } = session({ "auto_merge.open": () => { throw new Problem("no remote"); } });
  await it.make();
  expect([it.isMaking, failed]).toEqual([false, ["No remote"]]);
});

test("auto-merge of the one to come goes along, with its options", async () => {
  const { it, asked } = session();
  await it.turn(0, true);
  it.set(0, { ...usual, merge: "auto" });
  expect([it.isOn(0), it.isUsual(0), asked]).toEqual([true, false, []]);
  await it.make();
  expect(asked).toEqual([["auto_merge.open", { draft: false, settings: { ...usual, merge: "auto" } }]]);
});

test("auto-merge goes on only once the owner agreed to what it asks", async () => {
  const says = "It has commits by @sam";
  const { it, asked } = session({ "auto_merge.start": ({ agreed }: Servo.StartAutoMerge) => (agreed?.includes(says) ? {} : { asks: [says] }) });
  await it.turn(3, true);
  expect(it.asks).toEqual({ number: 3, all: [says] });
  await it.turn(3, true, it.asks!.all);
  expect(it.asks).toBeNull();
  expect(asked.at(-1)).toEqual(["auto_merge.start", { number: 3, settings: usual, agreed: [says] }]);
});

test("options are shown at once, and taken back when Servo refuses them", async () => {
  const { it, at, asked, failed } = session({ "auto_merge.set": () => { throw new Problem("no"); } });
  at.merge.pulls = [own(3, usual)];
  it.set(3, { ...usual, ci: false });
  expect(it.optionsOf(3).ci).toBe(false);
  await new Promise((done) => setTimeout(done));
  expect([it.optionsOf(3).ci, failed, asked.length]).toEqual([true, ["No"], 1]);
});

test("what is chosen can become what each pull request starts with", async () => {
  const { it, asked } = session();
  it.set(3, { ...usual, reply: false });
  await it.keep(3);
  expect(asked).toHaveLength(6);
  expect(asked).toContainEqual(["config.set", { key: "auto_merge.reply", value: false }]);
  expect([it.usual.reply, it.isUsual(3)]).toEqual([false, true]);
});

test("there is something to create a pull request for once the branch has changes that its base lacks", async () => {
  const files: Record<string, unknown[]> = { branch: [], uncommitted: [] };
  const views = [{ kind: "session" }, { kind: "uncommitted" }, { kind: "branch" }];
  const { it, at } = session({ "changes.views": () => ({ views }), changes: ({ view }: { view: { kind: string } }) => ({ files: files[view.kind] }) });
  expect(it.hasWork).toBeNull();
  await it.seeksWork();
  expect(it.hasWork).toBe(false);
  files.branch = [{ path: "a" }];
  await it.seeksWork();
  expect(it.hasWork).toBe(true);
  // What was merged is there already, and new work counts again.
  Object.assign(at, { pullHere: { state: "merged" } });
  await it.seeksWork();
  expect(it.hasWork).toBe(false);
  files.uncommitted = [{ path: "b" }];
  await it.seeksWork();
  expect(it.hasWork).toBe(true);
  // Without a repository there is nothing to compare.
  views.length = 1;
  await it.seeksWork();
  expect(it.hasWork).toBe(false);
});

test("where it stands is asked first when that is not known, and Servo uses its own options", async () => {
  const { at, it, asked } = session();
  const known = at.merge;
  at.mergeOf = (number) => at.merge?.pulls.find((one) => one.number === number) ?? null;
  at.merge = null as unknown as Servo.AutoMergeStatus;
  await it.turn(3, true);
  expect(asked).toEqual([["auto_merge.start", { number: 3, agreed: [] }]]);
  // One that turns out to be on is not started again.
  at.readMerge = async () => void (at.merge = { ...known, pulls: [own(3, usual)] });
  await it.turn(3, true);
  expect(asked).toHaveLength(1);
});
