import { readFileSync } from "node:fs";
import type * as Servo from "servo-protocol";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { Marks } from "../src/model/browser/marks";
import { Canvases } from "../src/model/canvases";

const facts = (name: string, version = 1, more: object = {}): Servo.CanvasFacts => ({ name, title: name, kind: "page", version, is_open: true, ...more });
const around = () => ({
  ask: vi.fn(async (method: string): Promise<object> => (method === "canvas.get" ? { version: 1, html: "<p>" } : {})), isInView: vi.fn(() => true), shows: vi.fn(), isFront: vi.fn(() => false), goes: vi.fn(), has: () => true, fails: vi.fn(),
  marks: new Marks(() => {}), draft: () => "",
});
/** A page that answers as the frame does. */
function plays(leaf: { takes: (frame: never, theme: string) => void }) {
  let port!: MessagePort;
  const heard: object[] = [];
  leaf.takes({ contentWindow: { postMessage: (given: object, _: string, [it]: MessagePort[]) => {
    heard.push(given);
    port = it!;
    port.onmessage = ({ data }) => heard.push(data);
  } } } as never, "dark");
  return { says: (it: object) => port.postMessage(it), heard };
}
const made: Canvases[] = [];
const canvasesIn = (it: ReturnType<typeof around>) => {
  const canvases = new Canvases(it as never);
  made.push(canvases);
  return canvases;
};
beforeEach(() => void vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] }));
afterEach(() => {
  for (const it of made.splice(0)) it.hides();
  vi.useRealTimers();
});

test("the first canvas opens the panel, and a later one only has a mark until somebody looks", () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [] });
  canvases.changes({ canvases: [facts("a")] });
  expect(to.shows.mock.lastCall).toEqual(["a", true]);
  canvases.changes({ canvases: [facts("a"), facts("b")] });
  expect(to.shows.mock.lastCall).toEqual(["b", false]);
  expect(canvases.hasNews("b")).toBe(true);
  canvases.sees("b");
  expect(canvases.hasNews("b")).toBe(false);
});

test("what was there when the session was opened is no news", () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a", 3)] });
  expect([to.shows.mock.calls.length, canvases.hasNews("a")]).toEqual([0, false]);
});

test("a new version takes the place of the older one once it is drawn", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a")] });
  const first = (await canvases.reads("a"))!;
  const page = plays(first);
  expect(page.heard[0]).toMatchObject({ html: "<p>", saved: null, theme: "dark" });
  page.says({ drawn: ["Error: one", "Error: one", "two\nat x"] });
  await first.drawn;
  expect(canvases.errorsOf("a")).toEqual([{ title: "Error: one", more: "", count: 2 }, { title: "two", more: "at x", count: 1 }]);

  to.ask.mockResolvedValue({ version: 2, html: "<b>" });
  canvases.changes({ canvases: [facts("a", 2)] });
  const answer = vi.fn();
  canvases.asked("canvas.draw", { name: "a", version: 2 }, answer);
  await vi.waitFor(() => expect(canvases.leavesOf("a")).toHaveLength(2));
  expect(canvases.leavesOf("a")[0]).toBe(first);
  const second = canvases.leavesOf("a")[1]!;
  plays(second).says({ drawn: [] });
  await vi.waitFor(() => expect(answer).toHaveBeenCalledWith({ is_shown: true, errors: [] }));
  expect(canvases.leavesOf("a")).toEqual([second]);
});

test("a page that never says that it is drawn is shown after a while", async () => {
  const canvases = canvasesIn(around());
  canvases.changes({ canvases: [facts("a")] });
  const leaf = (await canvases.reads("a"))!;
  plays(leaf);
  expect(leaf.isDrawn).toBe(false);
  vi.advanceTimersByTime(4500);
  expect(leaf.isDrawn).toBe(true);
});

test("out of view, nothing is drawn and nothing is seen", async () => {
  const to = around();
  to.isInView.mockReturnValue(false);
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a")] });
  const answer = vi.fn();
  canvases.asked("canvas.draw", { name: "a", version: 1 }, answer);
  await vi.waitFor(() => expect(answer).toHaveBeenLastCalledWith({ is_shown: false }));
  canvases.asked("canvas.look", { name: "a" }, answer);
  await vi.waitFor(() => expect(answer).toHaveBeenLastCalledWith({}));
  expect(to.ask).not.toHaveBeenCalledWith("canvas.get", { name: "a" });
  expect(canvases.asked("something.else", {}, answer)).toBe(false);
});

test("what a page keeps, asks, and opens", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a"), facts("board", 1, { kind: "plugin" })] });
  const page = plays((await canvases.reads("a"))!);
  page.says({ saves: { sort: "cost" } });
  page.says({ saves: { sort: "name" } });
  page.says({ calls: { id: 1, action: "merge", input: {} } });
  await vi.waitFor(() => expect(page.heard.at(-1)).toMatchObject({ answer: { id: 1, problem: expect.stringContaining("no plugin") } }));
  vi.advanceTimersByTime(300);
  expect(to.ask.mock.calls.filter(([it]) => it === "canvas.keep")).toEqual([["canvas.keep", { name: "a", saved: { sort: "name" } }]]);

  const board = plays((await canvases.reads("board"))!);
  to.ask.mockResolvedValueOnce({ result: 7 });
  board.says({ calls: { id: 2, action: "merge", input: { n: 1 } } });
  await vi.waitFor(() => expect(board.heard.at(-1)).toEqual({ answer: { id: 2, result: 7 } }));
  expect(to.ask).toHaveBeenLastCalledWith("canvas.call", { name: "board", action: "merge", input: { n: 1 } });
  canvases.gives({ name: "board", data: [1] });
  await vi.waitFor(() => expect(board.heard.at(-1)).toEqual({ data: [1] }));

  for (const no of ["javascript:alert(1)", "file:///etc/passwd", `https://a.example/${"x".repeat(4000)}`]) canvases.links(no);
  expect(canvases.link).toBeNull();
  canvases.links("https://a.example/1");
  canvases.links("https://a.example/2");
  expect(canvases.link).toBe("https://a.example/1");
  canvases.answered();
  expect(canvases.link).toBeNull();
});

test("a diagram of a page is drawn by the app, kept, and comes with the page the next time", async () => {
  const to = around();
  const drawing = { width: 10, height: 5, root: { name: "svg", attributes: {}, style: {}, inside: [] } };
  const diagrams = { draw: vi.fn(async (text: string) => (text === "pie" ? drawing : null)), problemOf: () => "Parse error on line 1" };
  const canvases = new Canvases(to as never, diagrams as never);
  made.push(canvases);
  canvases.changes({ canvases: [facts("a")] });
  const leaf = (await canvases.reads("a"))!;
  const page = plays(leaf);
  expect(page.heard[0]).toMatchObject({ styles: null, drawings: {} });
  page.says({ draws: { id: 1, text: "pie", width: 5000 } });
  await vi.waitFor(() => expect(page.heard.at(-1)).toEqual({ drawn: { id: 1, svg: '<svg width="10" height="5" role="img" style="--w:10px"></svg>' } }));
  expect(diagrams.draw).toHaveBeenCalledWith("pie", false, 960);
  expect(to.ask).toHaveBeenLastCalledWith("canvas.keep_drawing", { name: "a", text: "pie", svg: '<svg width="10" height="5" role="img" style="--w:10px"></svg>' });
  expect(Object.keys(leaf.page.drawings!)).toEqual(["pie"]);
  page.says({ draws: { id: 2, text: "nonsense" } });
  await vi.waitFor(() => expect(page.heard.at(-1)).toEqual({ drawn: { id: 2, problem: "Parse error on line 1" } }));

  // A page can ask for any number, and is not listened to beyond some.
  diagrams.draw.mockImplementation(() => new Promise(() => {}));
  for (let id = 10; id < 61; id += 1) page.says({ draws: { id, text: `pie ${id}` } });
  await vi.waitFor(() => expect(page.heard.at(-1)).toMatchObject({ drawn: { id: 60, problem: expect.stringContaining("too many") } }));
  expect(diagrams.draw).toHaveBeenCalledTimes(52);
});

test("another icon is there at once, and goes again when Servo does not take it", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a", 1, { icon: "table" })] });
  canvases.setIcon("a", "star");
  expect(canvases.of("a")).toMatchObject({ icon: "star", has_own_icon: true });
  expect(to.ask).toHaveBeenLastCalledWith("canvas.set_icon", { name: "a", icon: "star" });
  to.ask.mockRejectedValueOnce(new Error("no"));
  canvases.setIcon("a", null);
  expect(to.ask).toHaveBeenLastCalledWith("canvas.set_icon", { name: "a" });
  await vi.waitFor(() => expect(to.fails).toHaveBeenCalledTimes(1));
  expect(canvases.of("a")).toMatchObject({ icon: "star", has_own_icon: true });
});

test("what a page saved right before it is closed is kept at once, and once", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a")] });
  const page = plays((await canvases.reads("a"))!);
  page.says({ saves: 7 });
  page.says({ calls: { id: 1, action: "go", input: {} } });
  await vi.waitFor(() => expect(page.heard.at(-1)).toMatchObject({ answer: { id: 1 } }));
  const kept = () => to.ask.mock.calls.filter(([it]) => it === "canvas.keep");
  expect(kept()).toEqual([]);
  canvases.closes("a");
  expect(kept()).toEqual([["canvas.keep", { name: "a", saved: 7 }]]);
  vi.advanceTimersByTime(1000);
  expect(kept()).toHaveLength(1);
});

test("the small page of a closed one keeps, opens, and does nothing", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a", 1, { is_open: false })] });
  const leaf = (await canvases.previews("a"))!;
  const { says } = plays(leaf);
  says({ saves: 1 });
  says({ opens: "https://example.com" });
  says({ calls: { id: 1, action: "go", input: {} } });
  says({ drawn: [] });
  await leaf.drawn;
  await vi.advanceTimersByTimeAsync(1000);
  expect([to.ask.mock.calls.filter(([it]) => it !== "canvas.get"), canvases.link, canvases.leavesOf("a")]).toEqual([[], null, []]);
  leaf.ends();
});

test("one that the owner opens or closes is so at once, also when Servo says something older", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a", 1, { is_open: false })] });
  // Servo answers only once the page is drawn, which the page can't be before it is read.
  to.ask.mockImplementationOnce(() => new Promise(() => {}));
  canvases.opens("a");
  expect([canvases.open.length, to.goes.mock.calls]).toEqual([1, [["a"]]]);
  canvases.changes({ canvases: [facts("a", 1, { is_open: false })] });
  expect(canvases.open).toHaveLength(1);
  const reads = canvases.reads("a");
  expect(to.ask).toHaveBeenCalledTimes(1);
  canvases.changes({ canvases: [facts("a")] });
  expect((await reads)?.page.html).toBe("<p>");
  canvases.closes("a");
  canvases.changes({ canvases: [facts("a")] });
  expect([canvases.open.length, canvases.closed.length, canvases.leavesOf("a").length]).toEqual([0, 1, 0]);

  to.ask.mockRejectedValueOnce(new Error("no"));
  canvases.opens("a");
  await vi.waitFor(() => expect(to.fails).toHaveBeenCalledTimes(1));
  expect(canvases.open).toHaveLength(0);
  canvases.opens("gone");
  expect(to.fails).toHaveBeenCalledTimes(2);
});

test("the frame has the same policy on the web as in the Mac app", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  const [, web] = /FRAME_POLICY: &str = "([^"]+)"/.exec(read("../../../plugins/web/src/server.rs"))!;
  expect(web!.replace(/\\\s+/g, "")).toBe(`${read("../../shell/frame-policy.txt").trim()}; frame-ancestors 'self'`);
  const [, live] = /LIVE_POLICY: &str = "([^"]+)"/.exec(read("../../../plugins/web/src/server.rs"))!;
  expect(live!.replace(/\\\s+/g, "")).toBe(`${read("../../shell/live-policy.txt").trim()}; frame-ancestors 'self'`);
});

test("a page from a server is let through first, and its frame gets only its address", async () => {
  const to = { ...around(), reaches: vi.fn(async () => {}) };
  to.ask.mockImplementation(async (method: string) => (method === "canvas.get" ? { version: 1, html: "", address: "http://127.0.0.1:4000/a?b" } : {}));
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a")] });
  const leaf = (await canvases.reads("a"))!;
  expect(to.reaches).toHaveBeenCalledWith("http://127.0.0.1:4000/a?b");
  const postMessage = vi.fn();
  leaf.takes({ contentWindow: { postMessage } } as never, "dark");
  expect(postMessage.mock.calls[0]![0]).toEqual({ address: "http://127.0.0.1:4000/a?b", theme: "dark" });
  const port = postMessage.mock.calls[0]![2][0] as MessagePort;
  port.postMessage({ drawn: ["one"] });
  await leaf.drawn;
  expect(canvases.errorsOf("a").map((it) => it.title)).toEqual(["one"]);
  port.close();
});

test("a page from a server that is not there says so", async () => {
  vi.useFakeTimers();
  try {
    const to = around();
    to.ask.mockImplementation(async (method: string) => (method === "canvas.get" ? { version: 1, html: "", address: "http://127.0.0.1:4000/" } : {}));
    const canvases = canvasesIn(to);
    canvases.changes({ canvases: [facts("a")] });
    await canvases.reads("a");
    await vi.advanceTimersByTimeAsync(5000);
    expect(canvases.errorsOf("a")[0]?.title).toContain("did not load");
  } finally {
    vi.useRealTimers();
  }
});

test("the sites that a page was kept from are listed, and one that is allowed loads it again", async () => {
  const to = { ...around(), reachesSites: vi.fn(async () => {}) };
  let sites: string[] = [];
  to.ask.mockImplementation(async (method: string) => (method === "canvas.get" ? { version: 1, html: "<p>", sites } : {}));
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a")] });
  const first = (await canvases.reads("a"))!;
  const page = plays(first);
  page.says({ wants: { site: "cdn.example", kind: "script" } });
  page.says({ wants: { site: "cdn.example", kind: "data" } });
  // A page can say anything.
  for (const site of ["CDN.example", "a.example/b", "*.example", "127.0.0.1", "a.example:81", 3]) page.says({ wants: { site, kind: "data" } });
  page.says({ wants: { site: "b.example", kind: "<b>" } });
  page.says({ drawn: [] });
  await first.drawn;
  expect(canvases.wantsOf("a")).toEqual([{ site: "cdn.example", kinds: ["script", "data"], isAllowed: false }]);
  expect(canvases.errorsOf("a")).toEqual([]);

  canvases.allows("a", "cdn.example");
  canvases.allows("a", "cdn.example");
  expect(to.ask.mock.calls.filter(([method]) => method === "canvas.allow")).toEqual([["canvas.allow", { name: "a", site: "cdn.example" }]]);
  expect(canvases.wantsOf("a")[0]!.isAllowed).toBe(true);
  sites = ["cdn.example"];
  canvases.changes({ canvases: [{ ...facts("a"), sites }] });
  await vi.waitFor(() => expect(canvases.leavesOf("a")).toHaveLength(2));
  expect(to.reachesSites).toHaveBeenCalledWith(["cdn.example"]);
  expect(canvases.hasNews("a")).toBe(false);
  const again = plays(canvases.leavesOf("a")[1]!);
  again.says({ drawn: [] });
  await vi.waitFor(() => expect(canvases.leavesOf("a")).toHaveLength(1));
  expect(canvases.wantsOf("a")).toEqual([]);
});

test("a page answers what the owner points at, and only what has the right form counts", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  canvases.changes({ canvases: [facts("a")] });
  const leaf = (await canvases.reads("a"))!;
  const page = plays(leaf);
  expect(canvases.markable("a")).toBeNull();
  page.says({ drawn: [] });
  await leaf.drawn;
  let last = 0;
  const answers = (value: unknown) => vi.waitFor(() => {
    const { asks } = page.heard.at(-1) as { asks: { id: number; what: string; source?: string } };
    expect(asks.id).toBeGreaterThan(last);
    last = asks.id;
    page.says({ said: { id: asks.id, value } });
    return asks;
  });
  const box = { x: 1, y: 2, width: 30, height: 40 };
  const thing = { id: 1, what: "Row", name: `${"long ".repeat(50)}\n`, selector: "#a", text: 4, html: "<i>", box: { ...box, x: NaN } };
  const at = leaf.thingAt(5, 6);
  expect(await answers(thing)).toMatchObject({ what: "thingAt", args: [5, 6], source: expect.stringContaining("export default") });
  expect(await at).toMatchObject({ what: "Row", text: "", box: { x: 0, width: 30 } });
  expect((await at)!.name.length).toBeLessThanOrEqual(60);
  const odd = leaf.thingAt(5, 6);
  expect((await answers({ id: "1" })).source).toBeUndefined();
  expect(await odd).toBeNull();

  canvases.marksWith("a");
  expect(canvases.toolOn("a")).toBe("element");
  to.marks.add({ kind: "element", name: "Row", what: "Row", note: "Wider, please", address: leaf.address, box, thing: { ...thing, text: "", box } });
  canvases.pins();
  const pins = await answers(undefined);
  expect(pins).toMatchObject({ what: "pins", args: [[{ tag: "row", n: 1, selector: "#a" }]] });
  // What the owner writes is not for the page.
  expect(JSON.stringify(page.heard)).not.toContain("Wider");
});

test("a page whose server keeps Servo's script out can't be marked", async () => {
  const canvases = canvasesIn(around());
  canvases.changes({ canvases: [facts("a")] });
  const leaf = (await canvases.reads("a"))!;
  const page = plays(leaf);
  page.says({ drawn: [] });
  await leaf.drawn;
  canvases.marksWith("a");
  const at = leaf.thingAt(1, 1);
  await vi.waitFor(() => expect(page.heard.at(-1)).toHaveProperty("asks"));
  page.says({ said: { id: 1, problem: "TypeError: blocked" } });
  expect(await at).toBeNull();
  expect(canvases.toolOn("a")).toBeNull();
});

test("what was open the last time has its tab at once, and its page when the session is open", async () => {
  const to = around();
  const canvases = canvasesIn(to);
  expect(canvases.recalls([{ name: "a", title: "A" }, { name: "b", title: "B" }])).toBe(true);
  expect(canvases.open.map((it) => it.name)).toEqual(["a", "b"]);
  expect(canvases.areAwaited).toBe(true);
  canvases.comes();
  canvases.sees("a");
  // Reading a page would open the session.
  expect(to.ask).not.toHaveBeenCalled();
  canvases.changes({ canvases: [facts("a")] });
  expect(canvases.open.map((it) => it.name)).toEqual(["a"]);
  expect(canvases.hasNews("a")).toBe(false);
  expect(to.shows).not.toHaveBeenCalled();
  await vi.waitFor(() => expect(canvases.leavesOf("a")).toHaveLength(1));
  expect(canvases.recalls([{ name: "b", title: "B" }])).toBe(false);
});
