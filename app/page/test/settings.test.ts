import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { type Look, type LookChange, Looks, faceOf, rootOf, solidOf } from "../src/model/look";
import { choicesOf, linesOf, usable } from "../src/model/listing";
import { type Page, type Row, amount, found, numberIn, pagesOf, since, spent } from "../src/model/pages";
import { Settings } from "../src/model/settings";
import { NodeHost, SERVO, World, until } from "./world";

const LOOK: Look = { glass: true, lights: "monotone", theme: "system" };
const rowOf = (pages: Page[], id: string): Row =>
  pages.flatMap((it) => it.groups.flatMap((group) => group.rows)).find((it) => it.id === id)!;

describe("how the app looks", () => {
  test("what was not chosen is what it is by itself", () => {
    expect([solidOf(LOOK), solidOf({ ...LOOK, glass: false }), solidOf({ ...LOOK, solid: 60 })]).toEqual([95, 95, 60]);
    const { className, style } = rootOf({ ...LOOK, lights: "rainbow", size: 1.15 }, true);
    expect(className).toBe("sv k-twins light lt-rain");
    expect([style["--tz"], style["--cz"], style["--ui"]]).toEqual([1.15, 1, '"Geist",system-ui,sans-serif']);
  });

  test("a font's name can't end the style it is in", () => {
    expect(faceOf('A";color:red', "code")).toBe('"A\\";color:red",ui-monospace,monospace');
    expect(faceOf("San Francisco", "text")).toBe("-apple-system,system-ui,sans-serif");
  });

  test("a change shows at once, and null takes it back", async () => {
    const kept: unknown[] = [];
    const host = { look: async () => LOOK, prefer: async (it: unknown) => void kept.push(it) };
    const looks = new Looks(host as never);
    await looks.start();
    looks.set({ font: "Charter" });
    expect(looks.now.font).toBe("Charter");
    looks.set({ font: null });
    expect(looks.now).toEqual(LOOK);
    await until("both are kept", () => kept.length === 2);
    expect(kept).toEqual([{ font: "Charter" }, { font: null }]);
  });
});

describe("the zoom", () => {
  test("goes one step at a time, stops at its ends, and is forgotten at its own size", async () => {
    const looks = new Looks({ look: async () => LOOK, prefer: async () => {} } as never);
    await looks.start();
    const after = (...names: string[]) => (names.forEach((it) => looks.zoom(it)), looks.now.zoom);
    expect([after("zoom-in"), after("zoom-in"), after("zoom-out", "zoom-out")]).toEqual([1.1, 1.25, undefined]);
    expect(after(...Array<string>(20).fill("zoom-out"))).toBe(0.75);
    expect(after(...Array<string>(20).fill("zoom-in"))).toBe(2);
    expect(rootOf(looks.now, false).style["--zoom"]).toBe(2);
    expect(after("zoom-none")).toBeUndefined();
    expect([looks.zoom("back"), looks.now]).toEqual([false, LOOK]);
  });
});

describe("a slider", () => {
  test("doesn't jump back when its older values return from the shell", async () => {
    let heard: (look: Look) => void = () => {};
    const kept: { it: LookChange; done: () => void }[] = [];
    const host = {
      look: async (to: typeof heard) => ((heard = to), LOOK),
      prefer: (it: LookChange) => new Promise<void>((done) => kept.push({ it, done })),
    };
    const looks = new Looks(host as never);
    await looks.start();
    for (const solid of [70, 60, 50]) looks.set({ solid });
    expect(kept.map((it) => it.it)).toEqual([{ solid: 70 }]);
    heard({ ...LOOK, solid: 70, lights: "none" });
    expect([looks.now.solid, looks.now.lights]).toEqual([50, "none"]);
    kept[0]!.done();
    await until("the last one is sent", () => kept.length === 2);
    expect(kept[1]!.it).toEqual({ solid: 50 });
    kept[1]!.done();
  });
});

describe("a menu of models", () => {
  const model = (id: string, more = {}) => ({ id, ...more });
  const listed = { is: "listed" as const };
  const all = [
    { name: "a", state: listed, models: [model("one", { featured: true }), model("two"), model("three")] },
    { name: "b", state: listed, models: [model("new", { featured: true }), ...["w", "x", "y", "z"].map((it) => model(it)), model("bare", { unusable: "no_tools" })] },
  ];
  const choices = choicesOf(all as never, "b/x", (it) => it.name.toUpperCase());
  const shown = (words: string, open: string[] = []) =>
    linesOf(choices, words, new Set(open)).map((it) => ("more" in it ? `${it.more} more of ${it.of}` : `${it.group ?? ""}:${it.it.id}`));

  test("shows the newest of a long list and the chosen one, with a line for the rest", () => {
    expect(shown("")).toEqual(["A:a/one", ":a/two", ":a/three", "B:b/new", ":b/x", "3 more of B"]);
    expect(shown("", ["B"]).slice(3)).toEqual(["B:b/new", ":b/w", ":b/x", ":b/y", ":b/z"]);
    expect(usable(all[1] as never)).toHaveLength(5);
  });
  test("finds every model by its name and its provider's", () => {
    expect(shown("Z")).toEqual(["B:b/z"]);
    expect(shown("a t")).toEqual(["A:a/two", ":a/three"]);
    expect(shown("bare")).toEqual([]);
  });
});

describe("budgets", () => {
  test("a number is read as people write it", () => {
    expect(["$25", "12.50", "1,500", "2.5m", "200k", "1 million", "16 pt", ".5"].map(numberIn))
      .toEqual([25, 12.5, 1500, 2_500_000, 200_000, 1_000_000, 16, 0.5]);
    expect(["", "lots", "1.2.3", "-5"].map(numberIn)).toEqual([null, null, null, null]);
  });
  test("days, weeks from Monday, and months are those of UTC", () => {
    expect(since(new Date("2026-12-27T23:59:00Z"))).toEqual({ day: "2026-12-27", week: "2026-12-21", month: "2026-12-01" });
    expect(since(new Date("2026-12-28T00:00:00Z")).week).toBe("2026-12-28");
  });
  test("it says when a price is missing", () => {
    const rows = [{ day: "2026-12-26", cost: 5 }, { day: "2026-12-27", cost: 3 }, { day: "2026-12-28", cost: null }];
    expect(spent(rows as never, "2026-12-27")).toEqual({ cost: 3, isPartial: true });
    expect(spent(rows as never, "2026-12-29")).toEqual({ cost: 0, isPartial: false });
  });
  test("large numbers are read as words", () => {
    expect([200, 1500, 1e6, 2_500_000].map(amount)).toEqual(["200", "1,500", "1 million", "2.5 million"]);
  });
});

/** The window's state against a real `servo rpc`. */
describe.skipIf(!SERVO)("Servo's settings", { timeout: 30_000 }, () => {
  const inWorld = (run: (settings: Settings, world: World, pages: () => Page[]) => Promise<void>, env = {}) =>
    World.with([], "auto", async (world) => {
      const { SERVO_MODEL: _, ...rest } = world.env;
      const settings = new Settings(new NodeHost(SERVO!, { ...rest, ...env }, join(world.home, "settings")));
      try {
        await settings.start();
        await until("they are read", () => settings.isRead);
        await run(settings, world, () => pagesOf(settings, LOOK, () => {}));
      } finally {
        await settings.server.leave();
      }
    });
  const configOf = (world: World) => JSON.parse(readFileSync(join(world.home, ".servo/config.json"), "utf8"));

  test("a change shows at once and is in the config", () =>
    inWorld(async (settings, world, pages) => {
      const mode = rowOf(pages(), "permissions.mode").control!;
      if (mode.is !== "segments") throw new Error("not a choice");
      expect(mode.at).toBe("auto");
      mode.set("manual");
      expect(rowOf(pages(), "permissions.mode").control).toMatchObject({ at: "manual" });
      const cost = rowOf(pages(), "budgeting.limits.cost").control!;
      if (cost.is !== "number") throw new Error("not a number");
      cost.set(25);
      settings.setApp("bash_verbosity", "output");
      await settings.read();
      expect(configOf(world)).toMatchObject({
        permissions: { mode: "manual" }, budgeting: { limits: { cost: 25 } },
        experimental: { app: { bash_verbosity: "output" } },
      });
      expect(rowOf(pages(), "app.bash_verbosity").control).toMatchObject({ at: "output" });
      const again = rowOf(pages(), "budgeting.limits.cost").control!;
      if (again.is === "number") again.set(null);
      await settings.read();
      expect(configOf(world).budgeting?.limits?.cost).toBeUndefined();
    }));

  test("a refused change goes back and says why", () =>
    inWorld(async (settings, _, pages) => {
      settings.set("permissions.mode", "bogus");
      await until("it is refused", () => settings.refusal("permissions.mode") !== undefined);
      await settings.read();
      const row = rowOf(pages(), "permissions.mode");
      expect(row.control).toMatchObject({ at: "auto" });
      expect(row.bad).toContain("not a permission mode");
      settings.set("permissions.mode", "all");
      expect(rowOf(pages(), "permissions.mode").bad).toBeUndefined();
    }));

  test("rules for files keep what they say of the other", () =>
    inWorld(async (settings, world) => {
      settings.setRule("commands", "cargo test", "allow");
      settings.setRule("write", "docs/**", "ask");
      settings.setRule("read", "docs/**", "deny");
      await settings.read();
      expect(configOf(world).permissions).toMatchObject({
        commands: { "cargo test": "allow" }, files: { "docs/**": { read: "deny", write: "ask" } },
      });
      expect(settings.rules).toHaveLength(3);
      settings.setRule("read", "docs/**", null);
      settings.setRule("commands", "cargo test", null);
      await settings.read();
      expect(configOf(world).permissions.files).toEqual({ "docs/**": "ask" });
      expect(configOf(world).permissions.commands).toBeUndefined();
    }));

  test("what a variable decides can't be changed, and says so", () =>
    inWorld(async (_, __, pages) => {
      const row = rowOf(pages(), "model.default");
      expect(row.isFixed).toBe(true);
      expect(row.help).toContain("SERVO_MODEL");
    }, { SERVO_MODEL: "mock/scenario" }));

  test("only models that can check commands are offered for that, and who is sent them is said", () =>
    inWorld(async (settings, world, pages) => {
      const price = { input_micros: 1, output_micros: 1, conversation_micros: 0 };
      await settings.readModels();
      settings.reviewers = [
        { model: "anthropic/small", title: "The small model beside yours", provider: "Anthropic", fallback: true, price, receives: ["Anthropic"] },
        { model: "typesafe/jev-1.16", title: "Jev 1.16", provider: "TypeSafe", decides: true, price, receives: ["TypeSafe"] },
      ];
      settings.offers = {
        providers: [{ name: "anthropic", state: { is: "listed" }, models: [{ id: "small", display_name: "Small" }] }],
      } as never;
      const row = rowOf(pages(), "model.permissions");
      if (row.control?.is !== "menu") throw new Error("not a menu");
      expect(row.control.choices.map((it) => [it.name, it.group])).toEqual([
        ["Chosen by Servo", undefined], ["Small", "Anthropic"], ["Jev 1.16", "TypeSafe"],
      ]);
      expect(row.help).toMatch(/^Now Small\. .*gives its reason\. They are sent to Anthropic/);
      row.control.set("typesafe/jev-1.16");
      expect(rowOf(pages(), "model.permissions").help).toMatch(/^It sees .*gives no reason\. They are sent to TypeSafe/);
      await until("it is kept", () => configOf(world).model?.permissions === "typesafe/jev-1.16");
    }));

  test("what to be told of is the terminal's setting too", () =>
    inWorld(async (settings, world, pages) => {
      const flip = (id: string, on: boolean) => {
        const it = rowOf(pages(), id).control!;
        if (it.is === "switch") it.set(on);
      };
      flip("tell-finished", false);
      flip("tell-error", false);
      flip("tell-finished", true);
      await settings.read();
      expect(configOf(world).tui.notifications.on).toEqual(["needs_you", "finished"]);
      expect(rowOf(pages(), "tell-error").control).toMatchObject({ on: false });
    }));

  test("it says when macOS shows no notices, and what to do", () =>
    inWorld(async (settings, _, pages) => {
      const host = settings.host as NodeHost;
      await until("it is known", () => settings.notices === "on");
      expect(rowOf(pages(), "notices")).toBeUndefined();
      for (const [standing, name] of [["off", "Open System Settings"], ["unasked", "Turn on"]] as const) {
        host.standing = standing;
        host.comes(true);
        await until("it is seen", () => settings.notices === standing);
        expect(rowOf(pages(), "notices").act?.name).toBe(name);
      }
      const { act } = rowOf(pages(), "notices");
      if (act && "run" in act) act.run();
      await until("it is on", () => settings.notices === "on");
    }));

  test("a provider goes by the name that the owner gave it", () =>
    inWorld(async (settings, _, pages) => {
      await settings.readModels();
      const kind = { api: "chat", key: "", title: "llama.cpp", preset: "llamacpp" };
      settings.providers = [{ ...kind, name: "localwork" }, { ...kind, name: "llamacpp" }, { ...kind, name: "third" }, { api: "chat", key: "", name: "own" }];
      const offered = (name: string, display_name: string) => ({ name, display_name, state: { is: "listed" }, models: [] });
      settings.offers = { providers: [offered("localwork", "llama.cpp"), offered("third", "Third one")] } as never;
      const labels = settings.providers.map((it) => rowOf(pages(), `provider/${it.name}`).label);
      expect(labels).toEqual(["localwork", "llama.cpp", "Third one", "own"]);
    }));

  test("hosts limit the network while no mode is set, as Servo takes them", () =>
    inWorld(async (settings, _, pages) => {
      const at = () => rowOf(pages(), "sandbox.network.mode").control;
      settings.set("sandbox.mode", "macos");
      expect(at()).toMatchObject({ at: "open" });
      settings.setHosts(["github.com"]);
      expect(at()).toMatchObject({ at: "allowlist" });
      settings.set("sandbox.network.mode", "open");
      expect(at()).toMatchObject({ at: "open" });
    }));

  test("the search finds settings on every page", () =>
    inWorld(async (_, __, pages) => {
      expect(found(pages(), " TOKENS ").map((it) => it.name)).toEqual(["Budgets: stop a session at", "Agents: stop an agent at"]);
      expect(found(pages(), "rainbows")).toEqual([]);
      expect(found(pages(), "font").flatMap((it) => it.rows.map((row) => row.id))).toContain("mono");
    }));
});
