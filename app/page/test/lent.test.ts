import { mkdirSync, writeFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { join } from "node:path";
import { afterEach, describe, expect, test, vi } from "vitest";
import { Browser } from "../src/model/browser/browser";
import type { Chromium } from "../src/model/browser/views";
import { Desk } from "../src/model/desk";
import { NodeHost, SERVO, World, linesOf, until } from "./world";

/** One whose pages stay empty. */
const EMPTY: Chromium = { nears() {}, start: async () => {}, open: async () => {}, send() {}, place() {}, close() {}, take() {} };

/** The app on a Mac, where there is a browser. */
async function withBrowser(world: World) {
  const host = new NodeHost(SERVO!, world.env, join(world.home, "app"));
  Object.assign(host, { chromium: EMPTY });
  const desk = new Desk(host);
  world.desks.push({ desk, host });
  await desk.start();
  await until("the sessions are listed", () => desk.isListed);
  return desk;
}
async function says(desk: Desk, root: string, text: string) {
  const it = desk.newConversation(root);
  desk.shows(it);
  it.write(text);
  it.send();
  await until("the turn ends", () => linesOf(it).at(-1)?.startsWith("end") === true);
  await until("it is listed", () => !!desk.row(it.session!) && !it.isWorking);
  desk.leaves(it);
  expect(it.handle).toBeNull();
  return it;
}

afterEach(() => void vi.restoreAllMocks());

describe.skipIf(!SERVO)("the browser of a session that the app does not have open", { timeout: 40_000 }, () => {
  test("is there for a command, and the owner counts as there once they look", () =>
    World.with([{ text: "Hello" }, { run: ["browser read"] }, { text: "I read it." }], "all", async (world) => {
      const ran = vi.spyOn(Browser.prototype, "run").mockResolvedValue({ exit: 0, stdout: "Server 0\n", stderr: "" } as never);
      const app = await withBrowser(world);
      const root = await app.add(world.project);
      const mine = await says(app, root, "Say hello");
      const id = mine.session!;

      // Another window has no browser, and has the session go on.
      const other = await world.desk("other");
      await other.add(world.project);
      const there = other.conversation(id)!;
      other.shows(there);
      await there.open();
      const asked = vi.spyOn(app.server, "call");
      there.write("Read the page");
      there.send();
      await until("the browser is used", () => ran.mock.calls.length === 1);
      expect(asked.mock.calls.filter(([method]) => method === "sessions.open").map(([, it]) => it)).toEqual([expect.objectContaining({ id, as: "preview", browser: true })]);
      await until("the turn ends", () => linesOf(there).at(-1)?.startsWith("end") === true);
      expect(linesOf(there)).toContain("reply: I read it.");
      const surfaces = () => app.row(id)?.running?.surfaces;
      await until("only the other window counts", () => surfaces() === 1);

      app.shows(mine);
      await until("both count", () => surfaces() === 2);
      app.leaves(mine);
      await until("it is left", () => surfaces() === 1);
    }));

  test("is not waited for once it is turned off", () =>
    World.with([{ text: "Hello" }, { run: ["browser read"] }, { text: "There is none." }], "all", async (world) => {
      const ran = vi.spyOn(Browser.prototype, "run");
      const app = await withBrowser(world);
      const root = await app.add(world.project);
      const id = (await says(app, root, "Say hello")).session!;
      await app.server.ask("browser.lend", { on: false });
      const other = await world.desk("other");
      await other.add(world.project);
      const there = other.conversation(id)!;
      other.shows(there);
      there.write("Read the page");
      there.send();
      await until("the turn ends", () => linesOf(there).at(-1)?.startsWith("end") === true && linesOf(there).includes("reply: There is none."));
      expect(ran).not.toHaveBeenCalled();
    }));
});

describe.skipIf(!SERVO)("deleting the last session of a project", { timeout: 30_000 }, () => {
  test("offers to clear its browser too, and does so only when the owner says so", () =>
    World.with([{ text: "One" }, { text: "Two" }], "all", async (world) => {
      const app = await withBrowser(world);
      const root = await app.add(world.project);
      const [first, second] = [(await says(app, root, "1")).session!, (await says(app, root, "2")).session!];
      const profile = join(world.home, ".servo/browser/chromium", `project-${createHash("sha256").update(root).digest("hex").slice(0, 32)}`);
      mkdirSync(profile, { recursive: true });
      writeFileSync(join(profile, "page"), "x".repeat(5000));
      const asked = vi.spyOn(app.server, "ask");
      const cleared = () => asked.mock.calls.filter(([method]) => method === "browser.clear").length;
      const sheet = () => (app.manage.sheet?.is === "delete" ? app.manage.sheet : null);
      const offers = async (ids: string[]) => {
        app.manage.delete(ids);
        await until("it says what goes", () => !!sheet()?.all || !!sheet()?.problem);
        expect(sheet()!.problem).toBeNull();
        return sheet()!.browsers.map((it) => it.project);
      };
      expect(await offers([first])).toEqual([]);
      expect(await offers([first, second])).toEqual([root]);
      expect(sheet()!.clears).toBe(false);
      await app.manage.reallyDelete();
      expect(app.manage.toast?.text).toBe("Deleted 2 sessions");
      expect(cleared()).toBe(0);
    }));

  test("clears it once the session is gone", () =>
    World.with([{ text: "One" }], "all", async (world) => {
      const app = await withBrowser(world);
      const root = await app.add(world.project);
      const id = (await says(app, root, "1")).session!;
      const profile = join(world.home, ".servo/browser/chromium", `project-${createHash("sha256").update(root).digest("hex").slice(0, 32)}`);
      mkdirSync(profile, { recursive: true });
      writeFileSync(join(profile, "page"), "x".repeat(5000));
      app.manage.delete([id]);
      const sheet = () => (app.manage.sheet?.is === "delete" ? app.manage.sheet : null);
      await until("it says what goes", () => !!sheet()?.all);
      app.manage.clearsToo(true);
      await app.manage.reallyDelete();
      expect(app.manage.toast?.text).toMatch(/^Deleted “.*”\. Cleared the browser of work$/);
      const { projects } = await app.server.ask("browser.projects", { projects: [root] });
      expect(projects[0]?.bytes ?? 0).toBe(0);
    }));
});
