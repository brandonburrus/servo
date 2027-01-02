import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import type { Desk } from "../src/model/desk";
import { Looks } from "../src/model/look";
import { Place } from "../src/model/place";
import { type Asked, type Brought, type PanelHost, Quick, type Quote, type Refusal, type Target, type Told, WAITS, knownOf, sourceOf } from "../src/model/quick";
import { drawnKey, keyOf, whyNot } from "../src/model/shortcut";
import { type NodeHost, type Reply, SERVO, World, linesOf, until } from "./world";

const pressed = (code: string, ...held: ("ctrlKey" | "altKey" | "shiftKey" | "metaKey")[]) =>
  ({ code, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false, ...Object.fromEntries(held.map((it) => [it, true])) });

test("a shortcut is read from the keys, and drawn with the symbols of Apple in their order", () => {
  expect(keyOf(pressed("MetaLeft", "metaKey"))).toBeNull();
  expect(keyOf(pressed("KeyS", "metaKey", "altKey"))).toBe("Alt+Cmd+KeyS");
  expect(["Alt+Cmd+KeyS", "Ctrl+Alt+Shift+Cmd+Digit4", "Ctrl+Space", "Cmd+ArrowUp", "F5"].map(drawnKey)).toEqual(["⌥⌘S", "⌃⌥⇧⌘4", "⌃Space", "⌘↑", "F5"]);
  expect(whyNot("system", "Cmd+Space")).toBe("macOS already uses ⌘Space. Try another.");
});

test("the name of an app says where its text came from, in the letters that Servo takes", () => {
  expect(["TextEdit", "Google Chrome", "Pokémon (beta)", "メモ", null].map(sourceOf)).toEqual(["TextEdit", "Google-Chrome", "Pokemon-beta", "another-app", "another-app"]);
  expect(sourceOf("a ".repeat(40)).length).toBeLessThanOrEqual(40);
});

/** The panel, as the page of the window sees it. */
class Panel implements PanelHost {
  readonly items: string[] = [];
  readonly answers: Told[] = [];
  private heard: (said: unknown) => void = () => {};
  private n = 0;
  tell(said: Asked | Told) { this.answers.push(said as Told); }
  told(heard: (said: unknown) => void) { this.heard = heard; }
  bar(needs: number, isWorking: boolean, hasBadge: boolean) {
    expect(hasBadge).toBe(true);
    this.items.push(`${needs}${isWorking ? " working" : ""}`); }
  async opens() {}
  brought: () => Promise<Brought | null> = async () => null;
  brings(heard: () => void) { this.hears = heard; }
  hears = () => {};
  ground() {}
  opened = 0;
  open() { this.opened += 1; }
  hide() {}
  records() {}
  async takeKey() { return null; }
  asks(it: Asked) { this.heard(it); }
  /** Send `text`, and give what is said to that: nothing, or why it did not go. */
  async send(text: string, to: Target, opens = false, quote?: Quote): Promise<Refusal | null> {
    const n = (this.n += 1);
    this.asks({ is: "send", n, text, to, opens, ...(quote ? { quote } : {}) });
    let answer: Told | undefined;
    await until("it is answered", () => !!(answer = this.answers.find((it) => it.is !== "known" && it.n === n)));
    return answer!.is === "refused" ? answer!.why : null;
  }
  get last() { return this.n; }
}

interface Opened { world: World; desk: Desk; host: NodeHost; place: Place; panel: Panel; fresh: Target }
const opened = (replies: Reply[], run: (it: Opened) => Promise<void>, mode = "all") =>
  World.with(replies, mode, async (world) => {
    const { desk, host } = await world.opens();
    await desk.add(world.project);
    // The question of the first start is over.
    desk.hasSetUp(null, null);
    const place = new Place(desk);
    const panel = new Panel();
    new Quick(desk, place, panel, new Looks(host)).start();
    await run({ world, desk, host, place, panel, fresh: knownOf(desk).fresh[0]! });
  });

describe.skipIf(!SERVO)("the quick window", { timeout: 30_000 }, () => {
  test("starts a session behind the window, and leaves what is typed there alone", () =>
    opened([{ text: "Made.", pause: 0.5 }, { text: "More." }], async ({ desk, host, place, panel, fresh }) => {
      const before = place.conversation;
      before?.write("Half a thought");
      expect(await panel.send("Make a thing", fresh)).toBeNull();
      expect([place.conversation, before?.draft ?? "Half a thought", host.shown]).toEqual([before, "Half a thought", 0]);
      await until("the item shows that it works", () => panel.items.includes("0 working"));
      await until("it is done", () => panel.items.at(-1) === "0");
      const [row] = desk.items();
      const to = { ...fresh, session: row!.id };
      expect(await panel.send("And more", to, true)).toBeNull();
      expect([place.conversation?.session, host.shown]).toEqual([row!.id, 1]);
      await until("it answers", () => linesOf(place.conversation!).includes("reply: More."));
      expect(linesOf(place.conversation!).filter((it) => it.startsWith("user"))).toEqual(["user: Make a thing", "user: And more"]);
    }));

  test("reaches the same session after Servo began anew, also one that nobody looks at", () =>
    opened([
      { text: "word ".repeat(40), pause: 0.05, to: "First" }, { text: "First again.", to: "First" }, { text: "Second one.", to: "Second" },
    ], async ({ desk, host, panel, fresh }) => {
      expect(await panel.send("First", fresh)).toBeNull();
      await until("it works", () => knownOf(desk).works.length === 1);
      const first = knownOf(desk).works[0]!;
      const { child } = host;
      host.kill();
      await until("Servo is there again", () => host.child !== child && desk.server.state.is === "ready");
      expect(desk.hasOpen(first.session)).toBe(false);
      // It is opened before the first one is again, so it has the handle that one had.
      expect(await panel.send("Second", fresh)).toBeNull();
      await until("both are listed", () => desk.items().length === 2);
      const second = desk.items().find((it) => it.id !== first.session)!;
      expect(await panel.send("For the first", { ...fresh, session: first.session })).toBeNull();
      const said = (id: string) => {
        const it = desk.conversation(id)!;
        if (!it.viewers) desk.shows(it);
        return linesOf(it).filter((line) => line.startsWith("user"));
      };
      await until("each has its own", () => said(first.session).length === 2 && said(second.id).length === 1);
      expect(said(first.session)).toEqual(["user: First", "user: For the first"]);
      expect(said(second.id)).toEqual(["user: Second"]);
    }));

  test("sends the message of a new session that Servo lost before it was open", () =>
    opened([{ text: "Made." }], async ({ desk, host, panel, fresh }) => {
      host.kill();
      await host.gone;
      expect(await panel.send("Make a thing", fresh)).toBeNull();
      await until("it is there", () => desk.items().length === 1);
    }));

  test("shows a session that asks, and doesn't send past the question", () =>
    opened([{ run: ["touch hi.txt"] }, { text: "Done." }], async ({ desk, host, place, panel, fresh }) => {
      expect(await panel.send("Say hi", fresh)).toBeNull();
      await until("it asks", () => panel.items.at(-1) === "1");
      const [row] = knownOf(desk).needs;
      expect([row!.call, !!row!.line]).toEqual(["permission", true]);
      // What it is about is read after that, and told to the panel by itself.
      const last = () => panel.answers.findLast((it) => it.is === "known");
      await until("it says what about", () => { const it = last(); return it?.is === "known" && it.known.needs[0]?.line === "Step 1"; });
      expect(await panel.send("Go on", row!)).toEqual(WAITS);
      panel.asks({ is: "open", session: row!.session });
      expect([place.conversation?.session, host.shown]).toEqual([row!.session, 1]);
    }, "manual"));

  test("a folder that is not trusted keeps the message until the owner answers in the window", () =>
    opened([{ text: "Made." }], async ({ world, desk, place, panel }) => {
      const other = join(world.home, "other");
      mkdirSync(other);
      writeFileSync(join(other, ".mcp.json"), JSON.stringify({ mcpServers: { one: { command: "true" } } }));
      await desk.add(other);
      const to = knownOf(desk).fresh.find((it) => it.root.endsWith("/other"))!;
      const why = await panel.send("Make it", to);
      expect(why).toMatchObject({ act: "Look at it", goes: true });
      expect(place.conversation?.root).not.toBe(to.root);
      panel.asks({ is: "open", n: panel.last });
      expect(place.conversation?.stage).toMatchObject({ is: "needs", need: { kind: "trust" } });
      expect(desk.items()).toEqual([]);
    }));

  /** Hand `it` over as macOS does, and give what the quick window is told. */
  const brings = async (panel: Panel, it: Brought) => {
    let waits: Brought | null = it;
    panel.brought = async () => { const now = waits; waits = null; return now; };
    const before = panel.answers.length;
    panel.hears();
    let told: Told | undefined;
    await until("it is offered", () => !!(told = panel.answers.slice(before).find((one) => one.is === "offers")));
    return told!.is === "offers" ? told!.offer : null;
  };

  test("a folder from the Finder is only added once something is sent there", () =>
    opened([{ text: "Made." }], async ({ world, desk, panel }) => {
      const other = join(world.home, "other");
      mkdirSync(other);
      const before = knownOf(desk).fresh.length;
      const { to, asksFor } = (await brings(panel, { folder: other }))!;
      expect([to!.name, asksFor, panel.opened]).toEqual(["other", undefined, 1]);
      expect(knownOf(desk).fresh.length).toBe(before);
      writeFileSync(join(other, ".mcp.json"), JSON.stringify({ mcpServers: { one: { command: "true" } } }));
      expect(await panel.send("Make it", to!)).toMatchObject({ goes: true });
      panel.asks({ is: "drops" });
      expect(knownOf(desk).fresh.length).toBe(before);
      rmSync(join(other, ".mcp.json"));
      expect(await panel.send("Make it", to!)).toBeNull();
      expect(knownOf(desk).fresh.map((it) => it.root)).toContain(to!.root);
      await until("it is there", () => desk.items().some((it) => it.root === to!.root));
    }));

  test("a new folder that has to be trusted says so before anything is sent", () =>
    opened([], async ({ world, panel, fresh }) => {
      const other = join(world.home, "other");
      mkdirSync(other);
      writeFileSync(join(other, ".mcp.json"), JSON.stringify({ mcpServers: { one: { command: "true" } } }));
      expect((await brings(panel, { folder: other }))!.asksFor).toMatch(/other$/);
      expect(await brings(panel, { folder: world.project })).toEqual({ to: fresh });
    }));

  test("text from another app goes along as words that are not the owner's", () =>
    opened([{ text: "Made." }], async ({ desk, place, panel, fresh }) => {
      const quote = { text: "Names are cut off.\nSee @one", from: "Google Chrome" };
      expect(await brings(panel, { text: quote })).toEqual({ quote });
      expect(await panel.send("Fix it", fresh, true, quote)).toBeNull();
      await until("it is done", () => panel.items.at(-1) === "0" && desk.items().length === 1);
      const blocks = place.conversation!.transcript.loaded.map(({ block }) => block);
      expect(blocks.find((it) => it.kind === "user")).toMatchObject({ message: "Fix it" });
      expect(blocks.find((it) => it.kind === "outside")).toMatchObject({ from: "Google-Chrome", message: quote.text });
    }));

  test("text can start a chat, which adds no project", () =>
    opened([{ text: "Read." }], async ({ desk, panel, fresh }) => {
      const chats = knownOf(desk).fresh.find((it) => it.root === "chats")!;
      expect(await panel.send("What is it?", chats, false, { text: "One", from: "Notes" })).toBeNull();
      await until("it is there", () => desk.items().some((it) => it.root === "chats"));
      expect(desk.own.roots).toEqual([fresh.root]);
    }));

  test("text whose message could not go stands in the field as a quote", () =>
    opened([], async ({ world, place, panel }) => {
      const other = join(world.home, "other");
      mkdirSync(other);
      writeFileSync(join(other, ".mcp.json"), JSON.stringify({ mcpServers: { one: { command: "true" } } }));
      const { to } = (await brings(panel, { folder: other }))!;
      expect(await panel.send("Fix it", to!, false, { text: "One\nTwo", from: "Notes" })).toMatchObject({ goes: true });
      panel.asks({ is: "open", n: panel.last });
      place.conversation!.dismissNeed();
      expect(place.conversation!.draft).toBe("Fix it\n\nFrom Notes:\n\n> One\n> Two");
    }));

  test("commands are for the window of a session", () =>
    opened([], async ({ panel, fresh, desk }) => {
      for (const text of ["/compact", "! ls"]) expect((await panel.send(text, fresh))?.text).toBe("Commands run in the window of a session.");
      expect(desk.items()).toEqual([]);
    }));
});
