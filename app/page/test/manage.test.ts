import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { describe, expect, test, vi } from "vitest";
import { type Ask, askOf } from "../src/model/ask";
import { type Desk } from "../src/model/desk";
import { dayOf } from "../src/model/hall";
import { Manage, briefly, fileOf, quickly } from "../src/model/manage";
import { runsHere } from "../src/model/own";
import { Palette } from "../src/model/palette";
import { Place } from "../src/model/place";
import { folderOf } from "../src/model/project";
import { Settings } from "../src/model/settings";
import { SERVO, World, linesOf, until } from "./world";

test("the page by date has today, the week from Monday, and the rest", () => {
  const at = (day: number, hour = 12) => new Date(2026, 11, day, hour).getTime();
  // A Wednesday.
  const now = new Date(2026, 11, 30, 9);
  expect([at(30, 0), at(29, 23), at(28, 0), at(27, 23)].map((it) => dayOf(it, now))).toEqual(["Today", "This week", "This week", "Earlier"]);
  const sunday = new Date(2027, 0, 3, 9);
  expect([at(28, 0), at(27, 23)].map((it) => dayOf(it, sunday))).toEqual(["This week", "Earlier"]);
});

test("a title becomes the name of a file and never a path", () => {
  expect(fileOf("../a/b: c\\d\n")).toBe("-a-b- c-d");
  expect(fileOf(" . ")).toBe("Session");
  expect(fileOf("ü".repeat(200))).toHaveLength(80);
});

test("only a short command that hides nothing is answered without its card", () => {
  const ask = (line: string) => askOf({
    id: "1.0", order: 1, kind: "permission", state: "live", text: "", permission_id: "p", line,
    items: [{ kind: "command", verdict: "ask", suggested: "git push *", cause: { type: "mode", mode: "ask" } }],
  } as never, () => undefined);
  expect(quickly(ask("git push origin main"))).toMatchObject({ no: { kind: "no" }, once: { kind: "once" } });
  expect(quickly(ask(`echo ${"a".repeat(200)}`))).toBeNull();
  expect(quickly(ask("echo a\nrm b"))).toBeNull();
  // It is spelled out, so nothing is hidden.
  expect(ask("echo a\u202eb")!.command).toBe("echo a\\u{202e}b");
  expect(quickly(null)).toBeNull();
  // The sidebar doesn't show the command, so it can't be approved there.
  expect(briefly(ask("git push origin main"))).toBeNull();
});

test("only a short question with a few short choices is answered in the sidebar", () => {
  const ask = (title: string, choices: string[], more = {}) =>
    ({ kind: "question", id: "1.0", order: 1, title, choices: [], question: { id: "q", choices, takesSeveral: false, previews: [], ...more } }) as unknown as Ask;
  // What is shown is spelled out, and what is sent is what Servo offered.
  expect(briefly(ask("Which one?", ["left", "ri\u202eght"]))!.choices).toEqual([
    { name: "left", answer: { question_id: "q", reply: { answered_choices: { choices: ["left"] } } } },
    { name: "ri\\u{202e}ght", answer: { question_id: "q", reply: { answered_choices: { choices: ["ri\u202eght"] } } } },
  ]);
  expect(briefly(ask("Which one?", []))).toBeNull();
  expect(briefly(ask("Which one?", ["a", "b", "c", "d"]))).toBeNull();
  expect(briefly(ask("Which one?", ["a", "b".repeat(25)]))).toBeNull();
  expect(briefly(ask("Which one?", ["a", "b"], { takesSeveral: true }))).toBeNull();
  expect(briefly(ask("W".repeat(161), ["a", "b"]))).toBeNull();
  expect(briefly(ask("Which one?\nOr none", ["a", "b"]))).toBeNull();
});

test("a question that is not in the log yet is read again", async () => {
  const row = { id: "s", running: { state: "needs_you" } };
  const block = { id: "1.0", order: 1, kind: "question", state: "live", text: "", question_id: "q", question: "Which side?", choices: ["Left", "Right"] };
  let reads = 0;
  // The list says that a session waits a moment before its log has what it waits for.
  const ask = async (method: string) => (method === "sessions.read" ? { blocks: (reads += 1) > 2 ? [block] : [] } : null);
  const manage = new Manage({ server: { ask }, row: () => row, item: () => null } as unknown as Desk);
  manage.about("s");
  await vi.waitFor(() => expect(manage.known("s")).not.toBeNull());
  expect(briefly(manage.known("s")!.ask)?.choices.map((it) => it.name)).toEqual(["Left", "Right"]);
});

/** A desk with a session of one turn, which nobody looks at. */
async function begun(world: World, text = "Say hello") {
  const desk = await world.desk();
  const place = new Place(desk);
  const root = await desk.add(world.project);
  const id = await says(desk, root, text);
  return { desk, place, root, id };
}
async function says(desk: Desk, root: string, text: string) {
  const it = desk.newConversation(root);
  desk.shows(it);
  it.write(text);
  it.send();
  await until("the turn ends", () => linesOf(it).at(-1)?.startsWith("end") === true);
  await until("it is listed with its title", () => desk.item(it.session!)?.name === "The title");
  await until("it is idle", () => !it.isWorking);
  desk.leaves(it);
  return it.session!;
}
const names = (desk: Desk) => desk.items().map((it) => it.name);
const inWorld = (count: number, run: (world: World) => Promise<void>, mode = "all") =>
  World.with(Array.from({ length: count }, (_, n) => ({ text: `The answer is lemon ${n + 1}.` })), mode, run);

describe.skipIf(!SERVO)("managing sessions", { timeout: 30_000 }, () => {
  test("a pin and a name stay, also for another window", () =>
    inWorld(1, async (world) => {
      const { desk, id } = await begun(world);
      expect(await desk.manage.pin(id)).toBe(true);
      expect(desk.lists.pinned.map((it) => it.id)).toEqual([id]);
      expect(desk.lists.groups[0]).toMatchObject({ items: [] });
      desk.manage.rename(id);
      await desk.manage.renamed(id, "  Lemons  ");
      expect(desk.item(id)?.name).toBe("Lemons");
      desk.manage.rename(id);
      await desk.manage.renamed(id, " ");
      expect(desk.item(id)?.name).toBe("Lemons");
      await desk.leave();
      const again = await world.desk();
      // The host that still runs writes down its new name a moment later.
      await until("it has the name", () => again.lists.pinned[0]?.name === "Lemons");
    }));

  test("a name stays when the session is closed before the running list has it", () =>
    inWorld(1, async (world) => {
      const { desk, id } = await begun(world);
      const { cwd, title } = desk.row(id)!;
      const running = { state: "idle", since: new Date().toISOString(), line: "", agents: 0, surfaces: 0, attended: false } as const;
      const late = { changed: [{ id, cwd, title, running }], removed: [] };
      desk.manage.rename(id);
      await desk.manage.renamed(id, "Lemons");
      await desk.openHere(id)?.end();
      desk.told("sessions.changed", late);
      expect(desk.item(id)?.name).toBe("Lemons");
      expect(desk.conversation(id)?.title).toBe("Lemons");
      // Another terminal can name it too.
      desk.told("sessions.changed", { ...late, changed: [{ ...late.changed[0]!, title: "Limes" }] });
      expect(desk.item(id)?.name).toBe("Limes");
    }));

  test("a name that is typed in the title goes with its session", () =>
    inWorld(2, async (world) => {
      const { desk, place, root, id } = await begun(world);
      const other = await says(desk, root, "Again");
      place.open(id);
      desk.manage.rename(id, "title");
      place.open(other);
      expect(desk.manage.renames).toBe(null);
      expect(desk.item(id)?.name).toBe("The title");
      // One in the sidebar is still in view, so opening its session leaves it.
      desk.manage.rename(id);
      place.open(id);
      expect(desk.manage.renames).toEqual({ id, at: "sidebar" });
    }));

  test("archiving puts a session away, and undoing brings it back", () =>
    inWorld(2, async (world) => {
      const { desk, place, root, id } = await begun(world);
      const other = await says(desk, root, "Again");
      place.open(id);
      // In view its host runs, which has to end first.
      const it = place.conversation!;
      desk.shows(it);
      await until("it is read", () => it.isLoaded);
      await desk.manage.archive([id]);
      expect(desk.manage.toast?.text).toBe("Archived “The title”");
      expect(desk.items().map((one) => one.id)).toEqual([other]);
      expect(place.conversation?.session).toBe(other);
      expect((await desk.server.ask("sessions.list", { archived: true })).sessions.map((one) => one.id)).toEqual([id]);
      desk.arrange({ archived: true });
      await until("the archived one is shown", () => desk.items().length === 2);
      expect(desk.item(id)?.isArchived).toBe(true);
      desk.manage.toast!.act!.does();
      await until("it is back", () => desk.item(id)?.isArchived === false);
      await vi.waitFor(async () =>
        expect((await desk.server.ask("sessions.list", { archived: true })).sessions).toEqual([]));
    }));

  test("exports one where the owner says, and several beside what is there", () =>
    inWorld(2, async (world) => {
      const { desk, root, id } = await begun(world);
      const other = await says(desk, root, "Again");
      const { host } = world.desks[0]!;
      host.chosen = `${world.home}/one.md`;
      desk.manage.export([id]);
      await desk.manage.save();
      expect(readFileSync(host.chosen, "utf8")).toContain("lemon 1");
      expect(desk.manage).toMatchObject({ sheet: null, toast: { text: "Saved one.md" } });

      // The owner chose an old one, which goes only once the new one is there.
      writeFileSync(host.chosen, "old");
      desk.manage.export([`${id}x`]);
      await desk.manage.save();
      expect(readFileSync(host.chosen, "utf8")).toBe("old");
      desk.manage.export([id]);
      await desk.manage.save();
      expect(readFileSync(host.chosen, "utf8")).toContain("lemon 1");
      expect(desk.manage.toast?.text).toBe("Saved one.md");

      host.chosen = world.home;
      writeFileSync(`${world.home}/The title.json`, "mine");
      desk.manage.export([id, other]);
      desk.manage.shape({ format: "json" });
      await desk.manage.save();
      expect(desk.manage.toast?.text).toBe("Saved 2 files");
      expect(readFileSync(`${world.home}/The title.json`, "utf8")).toBe("mine");
      expect(readFileSync(`${world.home}/The title 2.json`, "utf8")).toContain("lemon 1");
      expect(existsSync(`${world.home}/The title 3.json`)).toBe(true);
    }));

  test("writes a file of the app once more only after the last time", () =>
    inWorld(1, async (world) => {
      const { desk } = await begun(world);
      await desk.saveAll();
      const { host } = world.desks[0]!;
      const wrote: string[] = [];
      let lets = () => {};
      host.write = async (_, text) => {
        if (!wrote.length) await new Promise<void>((done) => (lets = done));
        wrote.push(JSON.parse(text).k);
      };
      desk.keepDraft("k", "older");
      const first = desk.saveAll();
      desk.keepDraft("k", "newer");
      const second = desk.saveAll();
      await new Promise((done) => setTimeout(done));
      lets();
      await Promise.all([first, second]);
      expect(wrote).toEqual(["older", "newer"]);
    }));

  test("deletes only after saying what goes, and asks again when that changed", () =>
    inWorld(2, async (world) => {
      const { desk, place, id } = await begun(world);
      place.open(id);
      const it = place.conversation!;
      desk.shows(it);
      await until("it is read", () => it.isLoaded);
      desk.manage.delete([id]);
      const sheet = () => (desk.manage.sheet?.is === "delete" ? desk.manage.sheet : null);
      await until("it says what goes", () => !!sheet()?.all || !!sheet()?.problem);
      expect(sheet()!.problem).toBeNull();
      expect(sheet()!.all![0]).toMatchObject({ id, messages: 2, only_copy: false });
      it.write("More");
      it.send();
      await until("the second turn ends", () => linesOf(it).filter((line) => line.startsWith("end")).length === 2);
      await until("it is idle", () => !it.isWorking);
      await desk.manage.reallyDelete();
      expect(sheet()?.problem?.message).toContain("Something changed");
      expect(sheet()!.all![0]!.messages).toBe(4);
      await desk.manage.reallyDelete();
      expect(desk.manage).toMatchObject({ sheet: null, toast: { text: "Deleted “The title”" } });
      expect(names(desk)).toEqual([]);
      expect(place.conversation?.session ?? null).toBeNull();
      expect((await desk.server.ask("sessions.list", {})).sessions).toEqual([]);
    }));

  test("finds words that were said, on the page and with ⌘K", () =>
    inWorld(2, async (world) => {
      const { desk, place, root, id } = await begun(world);
      await says(desk, root, "Again");
      writeFileSync(`${world.project}/lemon.txt`, "");
      place.openAll();
      const hall = place.hall!;
      expect(hall.groups().flatMap((it) => it.items)).toHaveLength(2);
      hall.set({ text: "lemon 1" });
      await until("it is found", () => hall.items.length === 1);
      expect(hall.items[0]!.id).toBe(id);
      expect(hall.back()).toBe(true);
      expect(hall.items).toHaveLength(2);
      expect(hall.back()).toBe(false);

      const did: string[] = [];
      const palette = new Palette(place, { new: () => did.push("new"), sessions: () => {}, folder: () => {}, changes: () => {} });
      palette.type("lemon");
      await until("both kinds are found", () => new Set(palette.hits.map((it) => it.kind)).size === 2);
      expect(palette.hits.map((it) => it.kind)).toEqual(["In conversations", "In conversations", "Files"]);
      expect(palette.hits.at(-1)).toMatchObject({ name: "lemon.txt" });
      let found = 0;
      place.finds = (_, seq) => (found = seq);
      palette.hits[0]!.go();
      expect(place.hall).toBeNull();
      expect(place.conversation?.session).toBe(palette.hits[0]!.id.slice("said ".length));
      expect(found).toBeGreaterThan(0);
      palette.type("new ses");
      palette.at!.go();
      expect(did).toEqual(["new"]);
      // The words of a name are found in any order.
      palette.type("session new");
      expect(palette.hits.map((it) => it.name)).toContain("New session");
      palette.close();
    }));

  test("answers a question of a session that is not in view", () =>
    World.with([{ run: ["touch made"] }, { text: "Made." }], "manual", async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.write("Make it");
      it.send();
      await until("it asks", () => it.transcript.waiting.length === 1);
      const id = it.session!;
      desk.leaves(it);
      await until("its row says so", () => desk.item(id)?.state === "needsYou");
      desk.manage.about(id);
      await until("its question is known", () => !!desk.manage.known(id)?.ask);
      const quick = quickly(desk.manage.known(id)!.ask)!;
      expect(desk.manage.known(id)!.ask!.command).toBe("touch made");
      expect(await desk.manage.answer(id, quick.once)).toBe(true);
      await until("it did it", () => existsSync(`${world.project}/made`));
      await until("it is done", () => desk.item(id)?.state === "idle");
      expect(desk.manage.toast).toBeNull();
    }));

  test.each(["runs", "was stopped"])("goes on with a turn that failed in a session that is not in view and %s", (how) =>
    World.with([{ refuse: 400 }, { text: "Here it is." }], "all", async (world) => {
      const desk = await world.desk();
      const it = desk.newConversation(await desk.add(world.project));
      desk.shows(it);
      it.write("Find it");
      it.send();
      await until("it fails", () => !!it.failed);
      const id = it.session!;
      desk.leaves(it);
      if (how === "was stopped") execFileSync(SERVO!, ["session", "stop", "--all"], { env: world.env, stdio: "ignore" });
      expect(await desk.manage.retry(id)).toBe(true);
      const answers = async () => JSON.stringify((await desk.server.ask("sessions.read", { id })).blocks);
      let said = "";
      for (let n = 0; n < 100 && !said.includes("Here it is."); n += 1) {
        await new Promise((done) => setTimeout(done, 100));
        said = await answers();
      }
      expect(said).toContain("Here it is.");
    }));

  test("/config opens the settings window, and with words goes to Servo", () =>
    inWorld(1, async (world) => {
      const { desk, place, id } = await begun(world);
      place.open(id);
      let opened = 0;
      world.desks[0]!.host.openSettings = () => (opened += 1);
      expect(runsHere(place, place.conversation!, "config", "")).toBe(true);
      expect(opened).toBe(1);
      expect(runsHere(place, place.conversation!, "config", "model.default")).toBe(false);
      expect([opened, desk.manage.toast]).toEqual([1, null]);
    }));

  test("a workspace looks the same in the settings and the sidebar", () =>
    inWorld(1, async (world) => {
      const { desk, root } = await begun(world);
      const { host } = world.desks[0]!;
      await until("the app kept it", () => existsSync(`${host.folder}/workspaces.json`));
      const { NodeHost } = await import("./world");
      const settings = new Settings(new NodeHost(SERVO!, world.env, host.folder));
      await settings.start();
      try {
        await until("it is listed", () => settings.spaces.length === 1);
        settings.dress(root, { name: "Fruit", color: "lime", icon: "leaf" });
        await until("the sidebar has it", () => desk.lists.groups[0]?.name === "Fruit");
        expect(desk.lists.groups[0]).toMatchObject({ color: "lime", icon: "leaf" });
        await desk.dress(root, { name: "" });
        await until("the settings have it", () => settings.spaces[0]!.name === "work");
      } finally {
        await settings.server.leave();
      }
    }));

  test("a folder that was just opened gets a name and a color before its first session", () => World.with([], "auto", async (world) => {
    const desk = await world.desk();
    const root = await desk.add(world.project);
    const { host } = world.desks[0]!;
    await until("the app kept it", () => existsSync(`${host.folder}/workspaces.json`));
    const { NodeHost } = await import("./world");
    const settings = new Settings(new NodeHost(SERVO!, world.env, host.folder));
    await settings.start();
    try {
      await until("it is listed", () => settings.spaces.length === 1);
      settings.dress(root, { color: "teal" });
      settings.dress(root, { name: "Fresh" });
      // Servo works on both at once, so either can be there first.
      await until("the sidebar has both", () => desk.space(root).name === "Fresh" && desk.space(root).color === "teal");
      expect(settings.refusal(`workspace/${root}`)).toBeUndefined();
    } finally {
      await settings.server.leave();
    }
  }));
});

test("a name becomes a folder", () => {
  expect(folderOf("  Status page! ")).toBe("status-page");
  expect(folderOf("../Ünder/one")).toBe("ünder-one");
  expect(folderOf("…")).toBe("project");
});

describe.skipIf(!SERVO)("a new project", () => {
  const known = async (place: Place) => {
    place.projects(true);
    const it = place.project!;
    await until("its folder is known", () => it.parent !== null);
    return it;
  };

  test("is a folder with git, and what was typed goes along", () => World.with([], "auto", async (world) => {
    const desk = await world.desk();
    const place = new Place(desk);
    place.new(await desk.add(world.project));
    desk.hasSetUp(null, null);
    place.conversation!.write("Draw a page");
    const it = await known(place);
    // There is no `~/Projects`, so it goes beside the workspace.
    expect(it.parent).toBe(world.home);
    expect(it.canMake).toBe(false);
    it.set({ name: "Status page" });
    await it.make();
    expect(it.problem).toBeNull();
    const root = `${world.home}/status-page`;
    expect(place.project).toBeNull();
    expect(existsSync(`${root}/.git`)).toBe(true);
    expect(place.conversation).toMatchObject({ root, draft: "Draw a page" });
    await until("it is in the sidebar", () => desk.lists.groups.some((group) => group.root === root && group.name === "Status page"));

    // The same name again changes nothing.
    const again = await known(place);
    again.set({ name: "Status page" });
    await again.make();
    expect(again.problem?.code).toBe("exists");
    expect(place.project).toBe(again);
  }));

  test("goes where the last one went, or into ~/Projects", () => World.with([], "auto", async (world) => {
    mkdirSync(`${world.home}/Projects`);
    mkdirSync(`${world.home}/other`);
    const desk = await world.desk();
    const { host } = world.desks.find((it) => it.desk === desk)!;
    const place = new Place(desk);
    place.new(await desk.add(world.project));
    desk.hasSetUp(null, null);
    const it = await known(place);
    expect(it.parent).toBe(`${world.home}/Projects`);
    host.chosen = `${world.home}/other`;
    await it.choose();
    it.set({ name: "Notes", git: false });
    await it.make();
    expect(it.problem).toBeNull();
    expect(existsSync(`${world.home}/other/notes/.git`)).toBe(false);
    expect((await known(place)).parent).toBe(`${world.home}/other`);
  }));
});
