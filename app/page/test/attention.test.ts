import type * as Servo from "servo-protocol";
import { beforeEach, expect, test, vi } from "vitest";
import { Attention, isSilent, newsOf } from "../src/model/attention";

const store = new Map<string, string>();
beforeEach(() => {
  store.clear();
  vi.stubGlobal("localStorage", { getItem: (key: string) => store.get(key) ?? null, setItem: (key: string, text: string) => store.set(key, text) });
});

/** A session in the project `/work`, and an attention line whose Servo says `says`. */
function made(says: { memories: number; suggestions: number }, news: Servo.AutomationNews = { ran: 0, unfinished: 0 }) {
  const calls: [string, unknown][] = [];
  const did: string[] = [];
  const server = {
    state: { is: "ready" },
    call: (method: string, params: unknown, heard: (it: unknown) => void) => {
      calls.push([method, params]);
      heard(method === "automations.news" ? news : { ...says });
    },
  };
  const waiting: { id: string; name: string; used: number; since: number; mark?: string }[] = [];
  const at = {
    session: "here", root: "/work", mode: "auto", hasSilentReviewer: false, model: { name: "anthropic/b", main: null as string | null },
    pull: null as object | null, repository: { failedOf: () => 2 }, pulls: { show: (...what: unknown[]) => did.push(`show ${what.join()}`) },
    slash: { hasUnreadSide: false, showSide: () => did.push("side"), leavesSide: () => { at.slash.hasUnreadSide = false; } },
    run: (name: string) => did.push(name), set: (what: object) => did.push(JSON.stringify(what)),
  };
  const place = {
    desk: { lists: { waiting }, manage: { known: () => null }, row: () => undefined, host: { openSettings: (page: string) => did.push(`settings ${page}`) } },
    open: (id: string) => did.push(`open ${id}`), toTab: (tab: string) => did.push(tab), toPage: (it: { is: string }) => did.push(it.is),
  };
  const again = () => new Attention(() => server as never);
  let it = again();
  const all = (hasSide = true) => it.of(at as never, place as never, hasSide, (model) => model.split("/")[1]!.toUpperCase());
  return { at, all, calls, did, says, waiting, read: () => it.read("/work"), begin: () => it.begin(), texts: (hasSide = true) => all(hasSide).map((one) => one.text), restart: () => { it = again(); } };
}

test("what needs the owner comes first, in the order of the terminal", () => {
  const { at, all, waiting, read, begin, texts, did } = made({ memories: 2, suggestions: 1 }, { ran: 4, unfinished: 1 });
  waiting.push({ id: "other", name: "Export", used: 1, since: 5 }, { id: "here", name: "This one", used: 1, since: 5 });
  Object.assign(at, { hasSilentReviewer: true, model: { name: "x/b", main: "x/a" }, pull: { number: 7, state: "open" } });
  at.slash.hasUnreadSide = true;
  read();
  begin();
  const rest = [
    "The permission reviewer is not answering", "A is not answering, using B as your backup for now", "2 checks failed on #7", "Your side question has an answer",
    "4 automation runs since last time, 1 did not finish", "2 memories to approve", "Servo’s self-improvement has some suggestions",
  ];
  // The sidebar has a card for each session that waits.
  expect(texts()).toEqual(rest);
  expect(texts(false)).toEqual(["“Export” needs you", ...rest]);
  for (const it of all(false)) it.does();
  expect(did).toEqual(["open other", "settings permissions", '{"model":"x/a"}', "Pull requests", "show 7,checks", "side", "automations", "memory", "reflect"]);
});

test("a session that stopped is not said to wait", () => {
  const { waiting, all, texts } = made({ memories: 0, suggestions: 0 });
  waiting.push({ id: "a", name: "A", used: 1, since: 5, mark: "failed" }, { id: "b", name: "B", used: 1, since: 5, mark: "paused" });
  expect(texts(false)).toEqual(["“A” failed", "“B” is paused"]);
  expect(all(false).map((it) => it.call)).toEqual(["error", "warning"]);
});

test("what was put away comes back only when there is more of it", () => {
  const { all, texts, says, read, restart } = made({ memories: 2, suggestions: 3 });
  read();
  for (const it of all()) it.drop();
  expect(texts()).toEqual([]);
  says.memories = 1;
  read();
  expect(texts()).toEqual([]);
  says.memories = 2;
  read();
  expect(texts()).toEqual(["2 memories to approve"]);
  // The suggestions stay away when the app starts again, and nothing else does.
  restart();
  read();
  expect(texts()).toEqual(["2 memories to approve"]);
  says.suggestions = 4;
  read();
  expect(texts()).toHaveLength(2);
});

test("what is over and happens again is told again", () => {
  const { at, all, texts, waiting } = made({ memories: 0, suggestions: 0 });
  at.hasSilentReviewer = true;
  waiting.push({ id: "other", name: "Export", used: 1, since: 5 });
  for (const it of all(false)) it.drop();
  expect(texts(false)).toEqual([]);
  // With the sidebar open the session is not listed, but it waits all the same.
  expect(texts()).toEqual([]);
  expect(texts(false)).toEqual([]);
  at.hasSilentReviewer = false;
  waiting[0]!.since = 9;
  expect(texts(false)).toEqual(["“Export” needs you"]);
  at.hasSilentReviewer = true;
  expect(texts()).toEqual(["The permission reviewer is not answering"]);
});

test("the reviewer matters only in the mode that asks it, and after three failures in a row", () => {
  const { at, texts } = made({ memories: 0, suggestions: 0 });
  Object.assign(at, { hasSilentReviewer: true, mode: "manual" });
  expect(texts()).toEqual([]);
  const report = (...results: string[]) => ({ reviews: results.map((result) => ({ line: "ls", result })) }) as Servo.ReviewerReport;
  expect([report("failed", "failed"), report("failed", "allow", "failed", "failed"), report("allow", "failed", "failed", "failed"), null].map(isSilent)).toEqual([false, false, true, false]);
});

test("the news of the automations is asked for once, and only told when there is some", () => {
  const { begin, calls, texts } = made({ memories: 0, suggestions: 0 });
  begin();
  begin();
  expect(calls).toEqual([["automations.news", {}]]);
  expect(texts()).toEqual([]);
  expect(newsOf({ ran: 1, unfinished: 0 })).toBe("1 automation run since last time");
});
