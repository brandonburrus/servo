import { existsSync, mkdirSync, readFileSync } from "node:fs";
import { describe, expect, test } from "vitest";
import type * as Servo from "servo-protocol";
import { Hall } from "../src/model/hall";
import { Palette } from "../src/model/palette";
import { Place } from "../src/model/place";
import { knownOf } from "../src/model/quick";
import { CHATS, VIEW, type View, listsOf } from "../src/model/sidebar";
import { SERVO, World, linesOf, until } from "./world";

const row = (id: string, more: Partial<Servo.SessionRow> = {}): Servo.SessionRow => ({
  api: "messages", created_at: "2026-12-01T10:00:00Z", updated_at: "2026-12-01T10:00:00Z", cwd: "/a", root: "/a", id, model: "m", provider: "p",
  servo_version: "0", status: "active", title: `The ${id}`, ...more,
});
const chat = (id: string, more: Partial<Servo.SessionRow> = {}) => row(id, { chat: true, root: null, cwd: `/home/.servo/app/chats/${id}`, ...more });

test("the chats stand apart from the projects, however the others are grouped", () => {
  const rows = [row("a"), chat("one"), chat("two", { title: null }), chat("pin", { pinned: true })];
  const seen = (view: Partial<View>) => listsOf(rows, [], { seen: new Map(), inView: new Set(), whole: new Set(), view: { ...VIEW, ...view } });
  for (const group of ["workspace", "status", "none"] as const) {
    const lists = seen({ group });
    expect(lists.chats.items.map((it) => it.name).sort()).toEqual(["New chat", "The one"]);
    expect(lists.pinned.map((it) => it.name)).toEqual(["The pin"]);
    expect(lists.groups.map((it) => it.root)).toEqual(["/a"]);
    expect(lists.sections.flatMap((it) => it.items).map((it) => it.name)).toEqual(group === "workspace" ? [] : ["The a"]);
  }
  expect(seen({}).chats.isOff).toBe(false);
  expect(seen({ states: ["working"] }).chats.isOff).toBe(true);
});

test("a search leaves the sessions with every word in their name or in that of their project", () => {
  const spaces = [{ name: "Billing", root: "/b" }, { name: "Docs", root: "/d" }, { name: "Old", root: "/o" }];
  const rows = [
    row("limit", { root: "/b" }), row("refund", { root: "/b", pinned: true }), row("guide", { root: "/d" }), chat("limit2", { title: "A limit" }),
    row("asks", { root: "/d", title: "Which limit?", running: { state: "needs_you", since: "2026-12-01T10:00:00Z", client: null } as never }),
  ];
  const seen = (sought: string, view: Partial<View> = {}) => {
    const lists = listsOf(rows, spaces, { seen: new Map(), inView: new Set(), whole: new Set(), view: { ...VIEW, ...view }, sought });
    return {
      waiting: lists.waiting.map((it) => it.id), pinned: lists.pinned.map((it) => it.id), chats: lists.chats.isOff ? null : lists.chats.items.map((it) => it.id),
      groups: Object.fromEntries(lists.groups.filter((it) => !it.isOff).map((it) => [it.name, it.items.map((one) => one.id)])), all: lists.sections.flatMap((it) => it.items).map((it) => it.id),
    };
  };
  expect(seen("LIMIT")).toEqual({ waiting: ["asks"], pinned: [], chats: ["limit2"], groups: { Billing: ["limit"] }, all: [] });
  expect(seen("  limit billing ")).toEqual({ waiting: [], pinned: [], chats: null, groups: { Billing: ["limit"] }, all: [] });
  // The name of a project finds all of its sessions, and itself when it has none.
  expect(seen("billing")).toEqual({ waiting: [], pinned: ["refund"], chats: null, groups: { Billing: ["limit"] }, all: [] });
  expect(seen("old")).toEqual({ waiting: [], pinned: [], chats: null, groups: { Old: [] }, all: [] });
  expect(seen("limit", { group: "none" }).all).toEqual(["limit"]);
  expect(seen("nothing")).toEqual({ waiting: [], pinned: [], chats: null, groups: {}, all: [] });
  expect(seen("  ")).toEqual(seen(""));
});

describe.skipIf(!SERVO)("a chat", { timeout: 30_000 }, () => {
  const begun = async (world: World, said = "What is a bucket?") => {
    const { desk } = await world.opens();
    const place = new Place(desk);
    desk.hasSetUp(CHATS, null);
    const it = place.conversation!;
    it.write(said);
    it.send();
    await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
    await until("it is listed", () => desk.lists.chats.items.some((one) => one.id === it.session));
    await until("nothing goes on in it", () => place.canMakeProject);
    return { desk, place, it };
  };

  test("needs no project, and works in a folder of its own that goes with it", () => World.with([{ text: "A bucket." }], "all", async (world) => {
    const { desk, place, it } = await begun(world);
    expect([place.root, place.folder, desk.own.roots, desk.lists.groups]).toEqual([CHATS, null, [], []]);
    expect(it.cwd).toBe(`${world.home}/.servo/app/chats/${it.session}`);
    expect([it.isPanelOpen, it.panelTab, it.branchLabel]).toEqual([false, null, null]);
    it.showPanel(true, "Files");
    expect(it.isPanelOpen).toBe(false);
    expect(knownOf(desk).fresh).toMatchObject([{ root: CHATS, name: "Chats" }]);

    // Another window has it too, without the first start. It reads which sessions are the
    // app's as it starts, and this one writes that down a moment after it changed.
    await desk.saveAll();
    const again = await world.desk();
    expect(again.first).toBe(null);
    await until("it is there too", () => again.lists.chats.items.length === 1);

    // A new one leads to no project.
    place.newHere();
    expect(place.conversation).toMatchObject({ root: CHATS, isNew: true });
    await desk.manage.delete([it.session!]);
    await until("what goes is known", () => !!(desk.manage.sheet as { all?: unknown } | null)?.all);
    const { cwd } = it;
    await desk.manage.reallyDelete();
    await until("it is gone", () => desk.lists.chats.items.length === 0);
    expect(existsSync(cwd)).toBe(false);
  }));

  test("becomes a project with its conversation and its files, and goes on", () => World.with([{ run: ["echo hello > note.txt"] }, { text: "Done." }, { text: "Still here." }], "all", async (world) => {
    mkdirSync(`${world.home}/Projects/taken`, { recursive: true });
    const { desk, place, it } = await begun(world, "Write a note!");
    const palette = new Palette(place, {});
    palette.type("make this chat");
    expect(palette.hits.map((hit) => hit.name)).toEqual(["Make this chat a project"]);
    palette.hits[0]!.go();
    palette.close();
    const project = place.chatProject!;
    await until("its folder is known", () => project.parent !== null);
    expect(project.parent).toBe(`${world.home}/Projects`);
    expect(project.name).toMatch(/[\p{L}\p{N}]$/u);

    // Nothing is written over.
    await desk.server.ask("workspaces.create", { path: `${world.home}/Projects/full`, name: "Full", git: true });
    project.set({ name: "Full" });
    await project.make();
    expect(project.problem?.code).toBe("exists");
    expect(it.isChat).toBe(true);

    project.set({ name: "My notes" });
    const { session } = it;
    await project.make();
    expect(project.problem).toBe(null);
    const root = `${world.home}/Projects/my-notes`;
    expect([place.chatProject, place.conversation === it, it.session, it.root, it.cwd]).toEqual([null, true, session, root, root]);
    expect([it.isPanelOpen, it.panelTab, desk.own.projects]).toEqual([true, "Files", `${world.home}/Projects`]);
    expect(readFileSync(`${root}/note.txt`, "utf8")).toBe("hello\n");
    expect(existsSync(`${root}/.git`)).toBe(true);
    await until("it moved in the sidebar", () => desk.lists.chats.items.length === 0 && desk.lists.groups.some((group) => group.name === "My notes" && group.items.some((one) => one.id === session)));
    await until("its branch is known", () => !!it.branchLabel);

    it.write("And now?");
    it.send();
    await until("it goes on", () => linesOf(it).at(-2) === "reply: Still here." && linesOf(it).at(-1) === "end: completed");
  }));

  test("another window follows when it becomes a project", () => World.with([{ text: "Yes." }], "all", async (world) => {
    const { desk, it } = await begun(world);
    const other = await world.desk("other");
    await other.server.ask("sessions.make_project", { id: it.session!, path: `${world.home}/plain`, name: "Plain", git: false });
    await until("it is no chat here either", () => !it.isChat);
    expect(it.root).toBe(`${world.home}/plain`);
    expect(desk.lists.chats.items).toEqual([]);
  }));

  test("is followed also when the list was read before it had moved", () => World.with([{ text: "Yes." }], "all", async (world) => {
    const { desk, it } = await begun(world);
    const other = await world.desk("other");
    const [ask, before] = [desk.server.ask.bind(desk.server), await desk.server.ask("sessions.list", { after: null })];
    // Its host is gone by then.
    for (const one of before.sessions) one.running = null;
    let early = 0;
    desk.server.ask = ((method: string, asked: never) => (method === "sessions.list" && early++ === 0 ? Promise.resolve(before) : ask(method as never, asked))) as typeof desk.server.ask;
    await other.server.ask("sessions.make_project", { id: it.session!, path: `${world.home}/plain`, name: "Plain", git: false });
    await until("it is no chat here either", () => !it.isChat);
    expect(early).toBeGreaterThan(1);
    expect(it.root).toBe(`${world.home}/plain`);
  }));

  test("is searched for among the chats, and never as a folder", () => World.with([{ text: "A pail holds water." }], "all", async (world) => {
    const { desk, it } = await begun(world);
    const hall = new Hall(desk, CHATS);
    expect(hall.items.map((one) => one.id)).toEqual([it.session]);
    hall.set({ text: "holds water" });
    await until("what was said is found", () => hall.search.found.length === 1);
    expect(hall.items.map((one) => one.id)).toEqual([it.session]);
  }));

  test("is where the first start can end, and so is a new project", () => World.with([], "all", async (world) => {
    const { desk } = await world.opens();
    const place = new Place(desk);
    await desk.first!.chat();
    expect(desk.first!.problem).toBe(null);
    expect(desk.first!.steps).not.toContain("Trust");
    await desk.first!.finish();
    expect(desk.first).toBe(null);
    expect(place.conversation).toMatchObject({ root: CHATS, isNew: true });
    // What was typed for a chat goes along into a project.
    place.conversation!.write("Hi");
    place.conversation!.chooseRoot(world.project);
    expect(place.conversation).toMatchObject({ root: world.project, cwd: world.project, draft: "Hi" });

    const other = await world.desk("other");
    const there = new Place(other);
    there.projects(true);
    const project = there.project!;
    await until("its folder is known", () => project.parent !== null);
    expect(project.parent).toBe(world.home);
    project.set({ name: "First" });
    await project.make();
    await until("the next step is there", () => other.first?.step === "GitHub");
    await other.first!.finish();
    expect(there.conversation).toMatchObject({ root: `${world.home}/first`, isNew: true });
  }));
});
