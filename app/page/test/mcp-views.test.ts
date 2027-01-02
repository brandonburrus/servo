import { readFileSync } from "node:fs";
import type * as Servo from "servo-protocol";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { viewAt } from "../src/host/view-at";
import { McpViews, type Seat, USUAL } from "../src/model/mcp-views";

const facts = (id: string, tool = "list_errors", server = "errors"): Servo.McpViewFacts => ({ id, server, tool, title: "errors" });
const LOOK = { theme: "dark" as const, variables: { "--color-text-primary": "#eee" } };
type Page = Partial<Servo.McpViewPage>;

function around(page: Page = {}) {
  const ask = vi.fn(async (method: string, _: object): Promise<object> => (method === "mcp_view.get" ? { html: "<p>", arguments: { a: 1 }, result: { content: [] }, ...page } : method === "mcp_view.list" ? { pinned: [] } : { result: { ok: method } }));
  const reachesSites = vi.fn(async () => {});
  return { ask, open: vi.fn(async () => {}), reachesSites, puts: vi.fn(), fails: vi.fn(), host: () => ({ reachesSites }) };
}
const viewsIn = (it: ReturnType<typeof around>) => new McpViews(it as never);

/** What the window hears, which there is none of here. */
let hears: ((event: object) => void)[] = [];
let watches: [string, (event: object) => void][] = [];
/** What the keyboard does in the window. */
const happens = (name: string, event: object) => watches.forEach(([one, act]) => one === name && act(event));
beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  vi.stubGlobal("window", {
    addEventListener: (name: string, it: never) => (name === "message" ? hears.push(it) : watches.push([name, it])),
    removeEventListener: (_: string, it: never) => { hears = hears.filter((one) => one !== it); watches = watches.filter(([, one]) => one !== it); },
  });
  vi.stubGlobal("document", { activeElement: null, hasFocus: () => true });
  vi.stubGlobal("navigator", { language: "en-US" });
});
afterEach(() => {
  hears = [];
  watches = [];
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

/** A page that answers as a view does. */
function plays(seat: Seat) {
  const heard: { id?: number; method?: string; params?: object; result?: unknown; error?: { code: number; message: string } }[] = [];
  const contentWindow = { postMessage: (it: object) => heard.push(it) };
  const frame = { contentWindow, clientWidth: 800, clientHeight: 300, blur: vi.fn() };
  seat.takes(frame as never, LOOK);
  const says = (data: object, source: object = contentWindow) => hears.forEach((it) => it({ source, data }));
  let last = 0;
  const asks = async (method: string, params: object = {}) => {
    const id = (last += 1);
    says({ jsonrpc: "2.0", id, method, params });
    await vi.waitFor(() => expect(heard.some((it) => it.id === id)).toBe(true));
    return heard.find((it) => it.id === id)!;
  };
  return { frame, heard, says, asks, tells: (method: string, params: object = {}) => says({ jsonrpc: "2.0", method, params }) };
}
async function shown(to = around(), it = facts("v1")) {
  const views = viewsIn(to);
  const seat = views.seat(it);
  await seat.begins();
  const page = plays(seat);
  const begun = await page.asks("ui/initialize", { appCapabilities: { availableDisplayModes: ["fullscreen"] } });
  page.tells("ui/notifications/initialized");
  page.tells("ui/notifications/size-changed", { height: 240.4 });
  vi.advanceTimersByTime(200);
  return { to, views, seat, page, begun };
}

test("a view hears where it is, what its tool was given, and what came of it, and then shows", async () => {
  const { seat, page, begun } = await shown();
  expect(page.heard[0]).toEqual({ html: "<p>", theme: "dark", key: expect.any(String) });
  expect(begun.result).toMatchObject({ protocolVersion: "2026-01-26", hostContext: { theme: "dark", displayMode: "inline", containerDimensions: { width: 800 }, availableDisplayModes: ["inline", "fullscreen"] } });
  expect(page.heard.slice(2).map((it) => [it.method, it.params])).toEqual([["ui/notifications/tool-input", { arguments: { a: 1 } }], ["ui/notifications/tool-result", { content: [] }]]);
  expect([seat.stage, seat.height, seat.canFill]).toEqual(["there", 241, true]);
  // It is told of what changes, once.
  const { length } = page.heard;
  seat.looks({ ...LOOK, theme: "light" }, "inline");
  seat.looks({ ...LOOK, theme: "light" }, "inline");
  expect(page.heard.slice(length).map((it) => it.method)).toEqual(["ui/notifications/host-context-changed"]);
  seat.ends();
  expect(page.heard.at(-1)).toMatchObject({ method: "ui/resource-teardown" });
  expect([hears, watches]).toEqual([[], []]);
});

test("only its own frame is heard, and no height is too much", async () => {
  const { seat, page, views } = await shown();
  page.says({ jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 9 } }, {});
  for (const odd of [NaN, "9", -Infinity, null]) page.tells("ui/notifications/size-changed", { height: odd });
  for (const odd of [null, "a", 3, { jsonrpc: "2.0" }, { jsonrpc: "2.0", method: 4 }]) page.says(odd as never);
  // Its own word counts more than what the frame measures.
  page.says({ height: 7 });
  expect(seat.height).toBe(241);
  page.tells("ui/notifications/size-changed", { height: 1e9 });
  expect(seat.height).toBe(2000);
  // The next one of the same view begins as high as this was.
  expect([views.heightOf(facts("v2")), views.heightOf(facts("v3", "other"))]).toEqual([2000, USUAL]);
});

test("what it asks for goes to its server, and the rest is refused", async () => {
  const { to, page } = await shown();
  expect((await page.asks("tools/call", { name: "resolve", arguments: { id: 1 } })).result).toEqual({ ok: "mcp_view.call" });
  expect(to.ask).toHaveBeenLastCalledWith("mcp_view.call", { id: "v1", tool: "resolve", arguments: { id: 1 } });
  expect((await page.asks("resources/read", { uri: "ui://more" })).result).toEqual({ ok: "mcp_view.read" });
  expect((await page.asks("ping")).result).toEqual({});
  to.ask.mockRejectedValueOnce(new Error("The user refused it"));
  expect((await page.asks("tools/call", { name: "resolve" })).error).toMatchObject({ code: -32000, message: "The user refused it" });
  for (const [method, code] of [["tools/call", -32602], ["resources/read", -32602], ["canvas.list", -32601]] as const) expect((await page.asks(method)).error?.code).toBe(code);
});

test("a message waits in the field, and not more often than an owner could read", async () => {
  const { to, page } = await shown();
  const message = { role: "user", content: [{ type: "text", text: "Look into it" }, { type: "image" }] };
  expect((await page.asks("ui/message", message)).result).toEqual({});
  expect((await page.asks("ui/message", message)).error).toBeDefined();
  vi.advanceTimersByTime(3000);
  expect((await page.asks("ui/message", { content: { type: "text", text: "x".repeat(30_000) } })).error).toBeDefined();
  expect((await page.asks("ui/message", { content: [] })).error).toBeDefined();
  expect(to.puts.mock.calls).toEqual([["Look into it"]]);
});

test("what it wants the model to know goes with one message, the last of it", async () => {
  const { page, views } = await shown();
  await page.asks("ui/update-model-context", { content: [{ type: "text", text: "one" }] });
  await page.asks("ui/update-model-context", { structuredContent: { chosen: 2 } });
  const all = views.taken();
  expect(all.map((it) => it.text)).toEqual([{ from: "mcp-errors", text: '{"chosen":2}' }]);
  expect(views.taken()).toEqual([]);
  // A message that did not go gives it back, unless the view has said more.
  views.back(all);
  expect(views.taken()).toEqual(all);
  await page.asks("ui/update-model-context", { content: [{ type: "text", text: "three" }] });
  views.back(all);
  expect(views.taken()).toMatchObject([{ text: { text: "three" } }]);
  await page.asks("ui/update-model-context", { content: [{ type: "text", text: "four" }] });
  await page.asks("ui/update-model-context", { content: [] });
  // That it says nothing more is newer too, and another view of the server has words of its own.
  views.says(facts("v2", "other"), "five");
  views.back([...all, { of: "errors other", text: { from: "mcp-errors", text: "older" } }, { of: "errors third", text: { from: "mcp-errors", text: "six" } }]);
  expect(views.taken().map((it) => it.text.text).sort()).toEqual(["five", "six"]);
});

test("the keyboard goes back from a view that took it, and stays where the owner went", async () => {
  const { page, seat } = await shown();
  const at = document as { activeElement: unknown };
  const field = { isConnected: true, focus: vi.fn() };
  const takes = () => {
    happens("focusout", { target: field });
    at.activeElement = page.frame;
    happens("blur", { target: window });
  };
  takes();
  page.says({ pressed: "a guess" });
  expect((await page.asks("ui/request-display-mode", { mode: "fullscreen" })).result).toEqual({ mode: "inline" });
  vi.advanceTimersByTime(60);
  expect(field.focus).toHaveBeenCalledTimes(1);
  // With a press, which its frame tells.
  takes();
  page.says({ pressed: (page.heard[0] as unknown as { key: string }).key });
  vi.advanceTimersByTime(60);
  expect(field.focus).toHaveBeenCalledTimes(1);
  // Later, when the owner was elsewhere, it is taken again.
  happens("focusin", { target: field });
  vi.advanceTimersByTime(1000);
  takes();
  vi.advanceTimersByTime(60);
  expect(field.focus).toHaveBeenCalledTimes(2);
  happens("keydown", { key: "Tab" });
  takes();
  vi.advanceTimersByTime(60);
  expect(field.focus).toHaveBeenCalledTimes(2);
  happens("focusin", { target: field });
  vi.advanceTimersByTime(1000);
  happens("blur", { target: window });
  vi.advanceTimersByTime(60);
  expect(page.frame.blur).toHaveBeenCalledTimes(1);
  // One that goes on with it is stopped.
  expect(seat.stage).toBe("there");
  takes();
  vi.advanceTimersByTime(60);
  expect(seat.stage).toBe("failed");
  seat.ends();
});

test("a view never opens a session, and what the owner does with one does", async () => {
  const to = around();
  const views = viewsIn(to);
  views.presses(facts("v1"));
  const seat = views.seat(facts("v1"));
  await seat.begins();
  expect(to.open).toHaveBeenCalledTimes(1);
  views.begins();
  await views.seat(facts("v2")).begins();
  expect(to.open).toHaveBeenCalledTimes(1);
  const page = plays(seat);
  let done = (_: object) => {};
  to.ask.mockImplementationOnce(() => new Promise((it) => (done = it)));
  const call = page.asks("tools/call", { name: "resolve" });
  expect(views.isBusy).toBe(true);
  done({ result: {} });
  await call;
  expect(views.isBusy).toBe(false);
  views.ends();
  expect([views.isLive, views.isOpened("v1")]).toEqual([false, false]);
});

test("a link is a question, one at a time", async () => {
  const { page, views } = await shown();
  for (const no of ["javascript:alert(1)", "file:///a"]) expect((await page.asks("ui/open-link", { url: no })).error).toBeDefined();
  const first = page.asks("ui/open-link", { url: "https://a.example/1" });
  expect(views.link).toBe("https://a.example/1");
  page.says({ opens: "https://a.example/2" });
  expect(views.link).toBe("https://a.example/1");
  views.answered(true);
  expect((await first).result).toEqual({});
  page.says({ opens: "https://a.example/2" });
  expect(views.link).toBe("https://a.example/2");
  views.answered(false);
  expect(views.link).toBeNull();
});

test("a view gets the whole window only from where the owner is, and gives it back", async () => {
  const { page, views, seat } = await shown();
  expect((await page.asks("ui/request-display-mode", { mode: "fullscreen" })).result).toEqual({ mode: "inline" });
  (document as { activeElement: unknown }).activeElement = page.frame;
  expect((await page.asks("ui/request-display-mode", { mode: "fullscreen" })).result).toEqual({ mode: "inline" });
  page.says({ pressed: (page.heard[0] as unknown as { key: string }).key });
  expect((await page.asks("ui/request-display-mode", { mode: "fullscreen" })).result).toEqual({ mode: "fullscreen" });
  seat.looks(null, "fullscreen");
  page.tells("ui/notifications/size-changed", { height: 900 });
  expect(seat.height).toBe(241);
  expect((await page.asks("ui/request-display-mode", { mode: "pip" })).result).toEqual({ mode: "fullscreen" });
  expect((await page.asks("ui/request-display-mode", { mode: "inline" })).result).toEqual({ mode: "inline" });
  expect(views.whole).toBeNull();
});

test("sites are asked about once for all that wait, and nothing is there before", async () => {
  const sites = { connect: ["https://a.example"], resources: ["https://a.example", "https://*.b.example"], is_allowed: null as boolean | null };
  const to = around({ sites });
  const views = viewsIn(to);
  const [one, other] = [views.seat(facts("v1")), views.seat(facts("v2", "other"))];
  await Promise.all([one.begins(), other.begins()]);
  expect([one.stage, one.page, other.stage]).toEqual(["asks", null, "asks"]);
  expect(views.asks).toMatchObject({ title: "Let the “Errors” view load from 2 sites?", sites: ["a.example", "*.b.example"] });
  sites.is_allowed = true;
  views.answers(true);
  expect(views.asks).toBeNull();
  await vi.waitFor(() => expect(other.page).not.toBeNull());
  expect(to.ask).toHaveBeenCalledWith("mcp_view.sites", { id: "v1", is_allowed: true });
  expect(to.reachesSites).toHaveBeenCalledWith(["https://a.example", "https://*.b.example"]);
  expect(one.sites).toEqual({ connect: sites.connect, resources: sites.resources });
  // Refused, it still shows, and reaches nothing.
  sites.is_allowed = false;
  one.again();
  await vi.waitFor(() => expect(one.page).not.toBeNull());
  expect(one.sites).toEqual({ connect: [], resources: [] });
  other.ends();
  views.answers(true);
});

test("one that does not come says so, and can be tried again", async () => {
  const to = around();
  to.ask.mockRejectedValueOnce(new Error("gone"));
  const views = viewsIn(to);
  const seat = views.seat(facts("v1"));
  await seat.begins();
  expect(seat.stage).toBe("failed");
  seat.again();
  await vi.waitFor(() => expect(seat.page).not.toBeNull());
  plays(seat);
  vi.advanceTimersByTime(10_000);
  expect([seat.stage, seat.round]).toEqual(["failed", 1]);
  // One without a script never speaks, and shows once it has something to see.
  seat.again();
  await vi.waitFor(() => expect(seat.page).not.toBeNull());
  const page = plays(seat);
  page.says({ height: 90 });
  vi.advanceTimersByTime(1500);
  expect([seat.stage, seat.height]).toEqual(["there", 90]);
  // One that only took long to begin has what its tool gave all the same, and once.
  page.tells("ui/notifications/initialized");
  page.tells("ui/notifications/initialized");
  expect(page.heard.filter((it) => it.method === "ui/notifications/tool-result")).toHaveLength(1);
  // A third load is another page, which is not the view any more.
  seat.takes(page.frame as never, LOOK);
  expect(seat.stage).toBe("there");
  seat.takes(page.frame as never, LOOK);
  expect(seat.stage).toBe("failed");
  seat.ends();
});

test("a pin is there at once, its newest page takes the place, and one that Servo refuses goes back", async () => {
  const to = around();
  const views = viewsIn(to);
  views.pins(facts("v1"), true);
  views.pins(facts("v2", "release", "deploy"), true);
  expect([views.pinned.length, views.front?.id, views.isPinned(facts("v9"))]).toEqual([2, "v2", true]);
  views.minimizes(true);
  // A press on its line in the conversation brings it forward.
  views.presses(facts("v1"));
  expect([views.front?.id, views.isMinimized]).toEqual(["v1", false]);
  views.changes({ pinned: [facts("v3"), facts("v2", "release", "deploy")] });
  expect(views.front?.id).toBe("v3");
  await vi.waitFor(() => expect(to.ask).toHaveBeenCalledTimes(2));
  to.ask.mockRejectedValueOnce(new Error("no"));
  views.pins(facts("v3"), false);
  expect(views.pinned).toHaveLength(1);
  await vi.waitFor(() => expect(to.fails).toHaveBeenCalledTimes(1));
  expect(views.pinned).toHaveLength(2);
  // When the session closes they fold, until the owner wants them.
  views.begins();
  expect(views.isUp).toBe(true);
  views.ends();
  expect([views.front?.id, views.isUp]).toEqual(["v3", false]);
  views.minimizes(false);
  expect(views.isUp).toBe(true);
  // An older one opens and folds again.
  views.presses(facts("v8", "other"));
  expect(views.isOpened("v8")).toBe(true);
  views.folds(facts("v8", "other"));
  expect(views.isOpened("v8")).toBe(false);
});

test("the frame of a view has the same policy on the web as in the Mac app, and names its sites", () => {
  const read = (path: string) => readFileSync(new URL(path, import.meta.url), "utf8");
  const [, web] = /VIEW_POLICY: &str = "([^"]+)"/.exec(read("../../../plugins/web/src/server.rs"))!;
  expect(web!.replace(/\\\s+/g, "")).toBe(`${read("../../shell/view-policy.txt").trim()}; frame-ancestors 'self'`);
  // What lets a site into a policy is the same too.
  const code = (path: string) => /fn view_policy[^]*?\n}\n[^]*?fn is_site[^]*?\n}\n/.exec(read(path))![0].replace(/\/\/\/.*|,(?=\s*[)\]}])|\s+/g, "");
  expect(code("../../../plugins/web/src/server.rs")).toBe(code("../../shell/src/canvases.rs"));
  expect(viewAt("/view.html")({ connect: ["https://a.example", "wss://b.example"], resources: [] })).toBe("/view.html?connect=https://a.example,wss://b.example&resources=");
});
