import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { failedBy } from "../src/model/failed";
import type { Server } from "../src/model/server";
import { Setup, costOfChecks, checkerNote, fits, freeName, hostOf, offered } from "../src/model/setup";
import { short } from "../src/model/seen";
import { broughtBy } from "../src/model/start";
import { SERVO, World, linesOf, until } from "./world";

const choice = (name: string, more: Partial<Servo.ProviderChoice> = {}): Servo.ProviderChoice => ({
  name, title: name, base_url: `https://api.${name}.com/v1`, preset: name, ...more,
});
const names = (all: Servo.ProviderChoice[]) => all.map((it) => it.name);

describe("the providers", () => {
  const all = [
    choice("a"), choice("b", { key_env_set: ["B_KEY"] }), choice("typesafe"),
    choice("c", { local: true, running: true }), choice("d", { untested: true, preset: null }),
  ];
  test("that are ready come first, and those that nobody tried only when they are searched for", () => {
    expect(names(offered(all, ""))).toEqual(["b", "c", "a"]);
    expect(names(offered(all, "D"))).toEqual(["d"]);
    expect(names(offered(all, "typesafe"))).toEqual([]);
  });

  test("at an address get a name that is free", () => {
    expect(freeName("https://api.example.com/v1", [])).toBe("example");
    expect(freeName("https://api.example.com/v1", ["example", "example-2"])).toBe("example-3");
    expect(freeName("http://192.168.0.4:8080", [])).toBe("local");
    expect(freeName("http://localhost:1234/v1", [])).toBe("local");
    expect([hostOf("example.com"), hostOf("ftp://example.com"), hostOf("https://a b")]).toEqual([null, null, null]);
    expect([fits("eu-1.a_b"), fits("evil.com/x"), fits("a@b"), fits("")]).toEqual([true, false, false, false]);
  });
});

test("what checks cost is said in cents and dollars", () => {
  const price = (input: number, output: number) => ({ input_micros: input * 1e6, output_micros: output * 1e6, conversation_micros: 0 });
  expect(costOfChecks(price(0.1, 0.5))).toBe("About 4¢ to 25¢");
  expect(costOfChecks(price(4, 20))).toBe("About $1.70 to $10");
  expect(costOfChecks(price(0, 0))).toBe("Free");
  expect(costOfChecks(null)).toBe("");
  const local = { model: "o/q", title: "q", provider: "o" };
  expect(checkerNote(local, true)).toBe("Your main model, on this computer");
});

test("a folder that asks for trust says all that it brings", () => {
  const need: Servo.TrustNeed = {
    root: "/a", digest: "d", opens_without: false, keys: ["model"],
    files: [
      ".servo.json", ".mcp.json", ".servo/skills/one/SKILL.md", ".servo/skills/one/run.sh", ".agents/skills/two/SKILL.md",
      ".servo/agents/reviewer.md", "src/one/hidden.sh", "evil\u202e.md",
    ],
  };
  expect(broughtBy(need).map((it) => `${it.name}: ${it.what}`)).toEqual([
    ".servo.json: Sets model", ".mcp.json: MCP servers. Each starts only after you approve it",
    "2 skills: one, two", "1 agent: reviewer", expect.stringMatching(/^2 other files: src\/one\/hidden\.sh, evil[^\u202e]+\.md$/),
  ]);
});

test("a key that was refused can be changed", () => {
  expect(failedBy({ cause: "invalid_key", provider: "work" }, 3)).toEqual({ order: 3, provider: "work", remedies: ["fixKey", "tryAgain"] });
});

test("a server on this computer is asked for its models without a key", async () => {
  const asked: unknown[] = [];
  const server = {
    ask: (method: string, params: Servo.ProviderSetup) => {
      asked.push([method, params.key]);
      return Promise.resolve({ models: [{ id: "qwen" }] });
    },
  } as unknown as Server;
  const setup = new Setup(server);
  setup.choose(choice("ollama", { local: true, running: true }));
  await until("it answers", () => setup.isAnswered, 1000);
  expect(asked).toEqual([["providers.check", "none"]]);
  expect([setup.needsKey, setup.model]).toEqual([false, "qwen"]);
});

/** Without a model in the environment, as after the app was installed. */
const bare = (world: World) => {
  world.address = world.env.SERVO_BASE_URL!;
  for (const name of ["SERVO_MODEL", "SERVO_BASE_URL", "SERVO_API_KEY_ENV"]) delete world.env[name];
  writeFileSync(world.config, JSON.stringify({ sandbox: { mode: "none" } }));
};
const configOf = (world: World) => JSON.parse(readFileSync(world.config, "utf8")) as Record<string, any>;

describe.skipIf(!SERVO)("the first start", { timeout: 30_000 }, () => {
  test("goes from a folder to a session that answers", () =>
    World.with([{ refuse: 401 }, { text: "Hello." }], "all", async (world) => {
      bare(world);
      world.env.WRONG_KEY = "wrong";
      mkdirSync(join(world.project, ".servo/agents"), { recursive: true });
      writeFileSync(join(world.project, ".servo/agents/reviewer.md"), "---\nname: reviewer\ndescription: Reviews\n---\nReview.");
      const checks = { hooks: { handlers: [{ event: "tool_before", type: "command", command: "/bin/true" }] } };
      writeFileSync(join(world.project, ".servo.json"), JSON.stringify(checks));
      const { desk, host } = await world.opens();
      const first = desk.first!;
      expect(first.step).toBe("Folder");
      const ended: string[] = [];
      desk.settled = (root) => void ended.push(root);

      // Nothing is chosen, and nothing changes.
      await first.choose();
      expect([first.step, first.problem]).toEqual(["Folder", null]);
      host.chosen = world.project;
      await first.choose();
      expect(first.problem).toBe(null);
      expect(first.step).toBe("Trust");
      expect(broughtBy(first.need!).map((it) => it.name)).toEqual([".servo.json", "1 agent"]);
      await first.trust();
      expect(first.step).toBe("Provider");
      expect(first.canGoTo("Trust")).toBe(true);

      const { setup } = first;
      setup.other(world.address, "chat_completions", "work");
      first.hasPicked();
      const key = setup.key!;
      // The key is still about the provider.
      expect([first.step, first.stands]).toEqual(["Model", "Provider"]);
      expect(short(world.project)).toBe("~/work");
      key.use("none");
      await until("the server wants a key", () => key.check.is === "bad");
      expect(key.check).toMatchObject({ problem: { hint: "the server wants a key: paste one, or name the variable that holds it" } });
      // No test writes to a keychain, so a variable holds the key.
      key.use("variable");
      key.names("WRONG_KEY");
      await until("the key is refused", () => key.check.is === "bad");
      expect(setup.isAnswered).toBe(false);
      key.names("MOCK_API_KEY");
      await until("the key works", () => key.check.is === "good");
      expect(setup.models.map((it) => it.id).sort()).toEqual(["other", "scenario"]);
      expect(first.stands).toBe("Model");
      setup.picks("scenario");
      expect(configOf(world).providers).toBeUndefined();

      await first.toCheckers();
      expect(first.step).toBe("Permissions");
      expect(setup.offeredChecker?.model).toBe("work/scenario");
      const jev = setup.checkers!.find((it) => it.setup)!;
      setup.checksWith({ model: jev.model });
      expect(setup.lacksKey).toBe(true);
      setup.checksWith("all");
      expect(setup.lacksKey).toBe(false);
      await first.add();
      expect([setup.problem, first.problem]).toEqual([null, null]);
      // Nobody is signed in to GitHub here, and it can be left for later.
      expect([first.step, first.canGoTo("Permissions"), ended]).toEqual(["GitHub", false, []]);
      await first.finish();
      expect(desk.first).toBe(null);
      expect(ended).toEqual([world.project]);
      const config = configOf(world);
      expect(config.providers.work.api_key_env).toBe("MOCK_API_KEY");
      expect(config.permissions.mode).toBe("all");

      // It is trusted already. The provider refuses the key once, and another one is set.
      const it = desk.newConversation(world.project);
      desk.shows(it);
      it.readUsual();
      await until("the mode is known", () => it.usualMode === "all");
      it.write("Hello?");
      it.send();
      await until("the turn fails", () => it.failed !== null);
      expect([it.failed!.provider, it.failed!.remedies]).toEqual(["work", ["fixKey", "tryAgain"]]);
      await it.take("fixKey");
      expect(it.fixes).toBe("work");
      await expect(desk.server.ask("providers.set_key", { name: "work", key: { env: "WRONG_KEY" } })).rejects.toThrow();
      await desk.server.ask("providers.set_key", { name: "work", key: { env: "MOCK_API_KEY" } });
      it.hasFixed(true);
      expect([it.fixes, it.hasNewKey]).toEqual([null, true]);
      await it.take("tryAgain");
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect(linesOf(it)).toContain("reply: Hello.");
      expect(it.notice).toBe(null);
    }));

  test("is only about the folder and GitHub when there is a model", () =>
    World.with([], "all", async (world) => {
      const { desk, host } = await world.opens();
      host.chosen = world.project;
      const first = desk.first!;
      await first.choose();
      // Whether it asks about GitHub does not depend on how fast the folder was chosen.
      expect([first.step, first.steps]).toEqual(["GitHub", ["Folder", "GitHub"]]);
      await first.finish();
      expect(desk.first).toBe(null);
      expect(desk.own.roots).toEqual([world.project]);
      desk.remove(world.project);
      expect(desk.first!.step).toBe("Folder");
    }));

  test("asks for a model when there are workspaces and none", () =>
    World.with([], "all", async (world) => {
      const { host } = await world.opens();
      await host.write("workspaces", JSON.stringify({ roots: [world.project], sessions: [] }));
      const known = await world.opens();
      expect(known.desk.first).toBe(null);

      bare(world);
      const { desk } = await world.opens();
      const first = desk.first!;
      expect(first.steps).toEqual(["Provider", "Model", "Permissions"]);
      await until("the providers are listed", () => first.setup.choices !== null);
      // It can be left, and doesn't come back by itself.
      first.close();
      expect(desk.first).toBe(null);
      desk.isReady();
      await desk.server.ask("providers.list", {});
      expect(desk.first).toBe(null);

      const it = desk.newConversation(world.project);
      expect((await it.offers()).providers).toEqual([]);
      desk.setUp(it);
      expect(desk.first).not.toBe(null);
    }));

  test("a session that waits for trust still shows what it starts with", () =>
    World.with([{ text: "Hello." }], "manual", async (world) => {
      writeFileSync(join(world.project, ".mcp.json"), JSON.stringify({ mcpServers: { one: { command: "true" } } }));
      const { desk } = await world.opens();
      const it = desk.newConversation(world.project);
      desk.shows(it);
      it.readUsual();
      await until("the mode is known", () => it.now.mode === "manual");
      await it.set({ model: "mock/other" });
      it.write("Hello?");
      it.send();
      const seen = new Set<string>();
      it.subscribe(() => seen.add(`${it.now.model} ${it.now.mode}`));
      await until("it asks about trust", () => it.stage.is === "needs");
      const { need } = it.stage as { need: Servo.Need };
      if (need.kind !== "trust") throw new Error(need.kind);
      expect(broughtBy(need).map((one) => one.name)).toEqual([".mcp.json"]);
      it.again({ trust: { accept: true, digest: need.digest } });
      await until("the turn ends", () => linesOf(it).at(-1) === "end: completed");
      expect([...seen]).toEqual(["mock/other manual"]);
    }));
});
