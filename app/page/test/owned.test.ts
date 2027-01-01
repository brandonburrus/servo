import type * as Servo from "servo-protocol";
import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { NEW_AGENT, draftOf as agentDraft, writtenOf } from "../src/model/own-agents";
import { BUILT_IN_IDS, backOf, homeOf, offersOf, partAt, partIn, powersOf, restOf, room, runsOf } from "../src/model/own-pages";
import { NEW_SERVER, definitionOf, draftOf, lineOf, logoOf, pasted, wordsOf } from "../src/model/own-servers";
import { type Row, pagesOf } from "../src/model/pages";
import { Settings } from "../src/model/settings";
import { goesOf, partsOf } from "../src/model/stored";
import { NodeHost, SERVO, World, until } from "./world";

describe("the pages of one", () => {
  test("carry the project and any name", () => {
    const at = partAt("server-edit", "a/b", "/Users/sam/my api");
    expect(partIn(at)).toEqual({ is: "server-edit", root: "/Users/sam/my api", name: "a/b" });
    expect(["agents", "provider/openai", "agent/x", "workspace//Users/sam"].map(partIn)).toEqual([null, null, null, null]);
  });
  test("lead back to where they are from", () => {
    const back = (at: string) => backOf(partIn(at)!);
    expect(back(partAt("agent", "x"))).toBe("agents");
    expect(back(partAt("agent", "", "/p"))).toBe("workspace//p");
    expect(back(partAt("server-edit", ""))).toBe("mcp");
    expect(back(partAt("server-edit", "x", "/p"))).toBe(partAt("server", "x", "/p"));
    expect(homeOf(partIn(partAt("plugin-review", "x"))!)).toBe("plugins");
  });
});

describe("an agent", () => {
  test("keeps what its form does not show", () => {
    const old = {
      hash: "h", instructions: "Read.",
      agent: { name: "a", description: "x", path: "/a.md", scope: "user", limits: { cost_micros: 5e5, tokens: 9 }, read_only: true, worktree: true },
    } as const;
    const draft = agentDraft(old as never);
    expect([draft.writes, draft.stop]).toEqual(["no", 0.5]);
    expect(writtenOf(draft, old as never)).toMatchObject({ read_only: true, worktree: true, hash: "h", limits: { cost_micros: 5e5, tokens: 9 } });
    expect(writtenOf({ ...draft, writes: "yes", stop: null }, old as never)).toMatchObject({ read_only: false, worktree: false, limits: { cost_micros: null, tokens: 9 } });
  });
});

describe("an MCP server", () => {
  test("a command line is read with its quotes", () => {
    for (const words of [["-y", "a b"], ['say "hi"', "back\\slash"], ["it's"]]) expect(wordsOf(lineOf(words))).toEqual(words);
    expect(wordsOf(`-y  'a b' --x="c d" e\\ f`)).toEqual(["-y", "a b", "--x=c d", "e f"]);
  });

  test("a definition stays what it is when nothing is changed", () => {
    for (const it of [
      { type: "http", url: "https://x.example/mcp", headers: { "X-Team": "api", Authorization: { secret: "mcp-x" }, Key: "[redacted]" }, oauth: { client_id: "c", client_secret: { secret: "s" }, scopes: ["a", "b"], callback_port: 80 }, timeout_s: 45, extra: 1 },
      { type: "sse", url: "http://x.example", insecure: true },
      { command: "npx", args: ["-y", "a b"], env: { A: "1" }, cwd: "~/x", description: "For x", start: "eager" },
    ]) expect(definitionOf(draftOf("x", it))).toEqual(it);
  });

  test("a new secret goes to the keychain, and an old one stays until another is typed", () => {
    const draft = draftOf("x", { type: "http", url: "https://x.example", headers: { A: { secret: "mcp-a" } } });
    const [old] = draft.headers;
    const of = (value: string) => definitionOf({ ...draft, headers: [{ ...old!, value }] }).headers;
    expect([of(""), of("new")]).toEqual([{ A: { secret: "mcp-a" } }, { A: { given: "new" } }]);
  });

  test("what other programs have for one is read", () => {
    const own = { command: "npx", args: ["-y", "x@1"], env: { API_KEY: "k", FROM: "${HOME}", STAGE: "dev" } };
    for (const text of [{ mcpServers: { "My Server": own } }, { servers: { "My Server": own } }, { mcp: { servers: { "My Server": own } } }, { "My Server": own }])
      expect(pasted(JSON.stringify(text))).toMatchObject({ name: "my-server", kind: "mac", command: "npx", args: "-y x@1" });
    const draft = pasted(`"errors": ${JSON.stringify(own)},`)!;
    expect(draft.name).toBe("errors");
    expect(definitionOf(draft).env).toEqual({ API_KEY: { given: "k" }, FROM: "${HOME}", STAGE: "dev" });
    expect(pasted('{"url":"https://x.example/sse","type":"sse"}')).toMatchObject({ name: "", kind: "web", isSse: true });
    expect(["", "npx -y x", "[]", '{"a":1}'].map(pasted)).toEqual([null, null, null, null]);
  });

  test("its logo is that of its host or its program", () => {
    expect(logoOf({ url: "https://api.githubcopilot.com/mcp" })).toBe("github");
    expect(logoOf({ url: "https://mcp.linear.app/mcp" })).toBe("linear");
    expect(logoOf({ url: "https://notlinear.app.evil.example" })).toBeNull();
    expect(logoOf({ command: "npx", args: ["-y", "@notionhq/notion-mcp-server"] })).toBe("notion");
    // A folder on the way says nothing.
    expect(logoOf({ command: "/Users/sam/github/tool" })).toBeNull();
    expect([logoOf(undefined), logoOf({ url: "x" }), logoOf({ command: "cat" })]).toEqual([null, null, null]);
  });

  test("a long list of tools is folded", () => {
    const tools = Array.from({ length: 9 }, (_, n) => ({ name: `t${n}`, description: "Does it. Then more\nand more." }));
    const rows = (isWhole: boolean) => offersOf({ tools }, null, null as never, isWhole, () => {})[0]!.rows;
    expect(rows(false).map((it) => it.label)).toEqual(["t0", "t1", "t2", "6 more"]);
    expect(rows(true)).toHaveLength(10);
    expect(rows(false)[0]!.help).toBe("Does it");
  });
});

describe("storage", () => {
  test("sizes are those of the limits", () => {
    expect([0, 10, 1024 ** 2, 1.5 * 1024 ** 3, 16 * 1024 ** 3, 1023.9 * 1024 ** 2].map(room)).toEqual(["Nothing", "1 KB", "1 MB", "1.5 GB", "16 GB", "1 GB"]);
  });
  test("a kind that the app does not know is with the rest", () => {
    const parts = partsOf({ total: 60, next: "", parts: [["snapshots", 10], ["checkpoints", 20], ["new", 30]].map(([name, bytes]) => ({ name, bytes, note: "" })) } as never);
    expect(parts.filter((it) => it.bytes)).toEqual([{ name: "Restore points", bytes: 30 }, { name: "Everything else", bytes: 30 }]);
    expect(goesOf({ total: 0, freed: [{ id: "a", kinds: [{ kind: "jobs", bytes: 1 }] }, { id: "b", kinds: [{ kind: "jobs", bytes: 2 }] }] } as never)).toMatchObject([{ name: "Job logs", bytes: 3 }]);
  });
});

/** The pages against a real `servo rpc`. */
describe.skipIf(!SERVO)("what is the owner's own", { timeout: 60_000 }, () => {
  const inWorld = (run: (settings: Settings, world: World, row: (id: string) => Row) => Promise<void>) =>
    World.with([], "auto", async (world) => {
      const settings = new Settings(new NodeHost(SERVO!, world.env, join(world.home, "settings")));
      try {
        await settings.start();
        await until("they are read", () => settings.isRead && !!settings.agents.of(null) && !!settings.servers.of(null) && !!settings.packages.all);
        await run(settings, world, (id) =>
          pagesOf(settings, { glass: true, lights: "none", theme: "system" }, () => {}).flatMap((it) => it.groups.flatMap((group) => group.rows)).find((it) => it.id === id)!);
      } finally {
        await settings.server.leave();
      }
    });
  const configOf = (world: World) => JSON.parse(readFileSync(join(world.home, ".servo/config.json"), "utf8"));

  test("an agent is made, changed and deleted", () =>
    inWorld(async (settings, world, row) => {
      const { agents } = settings;
      const file = join(world.home, ".servo/agents/checker.md");
      await agents.save(null, { ...NEW_AGENT, name: "checker", about: "Checks a diff.", text: "Read it.", writes: "no", stop: 2 }, null);
      expect(readFileSync(file, "utf8")).toContain("Read it.");
      expect(row("agent checker")).toMatchObject({ help: "Checks a diff.", act: { name: "Edit" } });
      const text = await agents.text(null, agents.of(null)!.find((it) => it.name === "checker")!.path);
      expect(agentDraft(text)).toMatchObject({ writes: "no", stop: 2, text: expect.stringContaining("Read it.") });
      await agents.save(null, { ...agentDraft(text), effort: "high", writes: "worktree" }, text);
      expect(row("agent checker").text).toBe("High");
      // Somebody else changed the file meanwhile.
      await expect(agents.save(null, agentDraft(text), text)).rejects.toThrow();
      await agents.remove(null, await agents.text(null, text.agent.path));
      expect(existsSync(file)).toBe(false);
      expect(row("agent checker")).toBeUndefined();
    }));

  test("every built-in plugin on the page can be turned off and on", () =>
    inWorld(async (settings, world) => {
      for (const id of BUILT_IN_IDS) settings.set(`${id}.disabled`, true);
      expect(settings.value("goals.disabled")).toBe(true);
      await settings.read();
      expect(BUILT_IN_IDS.filter((id) => settings.refusal(`${id}.disabled`))).toEqual([]);
      expect(BUILT_IN_IDS.filter((id) => configOf(world)[id]?.disabled !== true)).toEqual([]);
      settings.set("goals.disabled", null);
      await settings.read();
      expect(configOf(world).goals?.disabled).toBeUndefined();
    }));

  test("a server is added, turned off, checked and removed", () =>
    inWorld(async (settings, world, row) => {
      const { servers } = settings;
      const draft = { ...NEW_SERVER, name: "errors", kind: "mac" as const, command: "/no/such/program", args: "--a 'b c'" };
      expect((await servers.tries(null, draft)).state).toBe("failed");
      expect(configOf(world).mcp?.servers?.errors).toBeUndefined();
      await servers.save(null, draft, null);
      expect(configOf(world).mcp.servers.errors).toEqual({ command: "/no/such/program", args: ["--a", "b c"] });
      await servers.turn(null, "errors", false);
      expect(row("server errors").text).toBe("Off");
      const one = servers.find(null, "errors")!;
      await servers.save(null, { ...draftOf("errors", one.definition), about: "Errors" }, one);
      // Changing one that is off leaves it off.
      expect(configOf(world).mcp.servers.errors).toMatchObject({ description: "Errors", disabled: true });
      await servers.turn(null, "errors", true);
      expect(servers.find(null, "errors")!.state).toBe("on");
      await servers.check(null, "errors");
      expect(servers.looked(null, "errors").checked?.problem).toBeTruthy();
      expect(await servers.remove(null, "errors")).toBe(true);
      expect(row("server errors")).toBeUndefined();
    }));

  test("what a project brings is apart, and its server waits for a yes", () =>
    inWorld(async (settings, world, row) => {
      const { agents, servers } = settings;
      const { project } = world;
      const file = join(project, ".servo.json");
      writeFileSync(file, JSON.stringify({ mcp: { servers: { tool: { command: "/no/such/tool" } } } }));
      await expect(agents.save(project, { ...NEW_AGENT, name: "ours", about: "Ours.", text: "Do it." }, null)).rejects.toThrow("not trusted");
      execFileSync(SERVO!, ["trust", "grant"], { cwd: project, env: world.env, stdio: "ignore" });
      await agents.save(project, { ...NEW_AGENT, name: "ours", about: "Ours.", text: "Do it." }, null);
      expect(existsSync(join(project, ".servo/agents/ours.md"))).toBe(true);
      expect([agents.of(project)!.map((it) => it.name), agents.of(null)]).toEqual([["ours"], []]);
      await servers.read(project);
      const waits = servers.find(project, "tool")!;
      expect([waits.state, servers.of(null)]).toEqual(["needs_approval", []]);
      expect(row("server tool")).toBeUndefined();
      await servers.save(project, draftOf("tool", waits.definition), waits);
      expect(servers.find(project, "tool")!.state).toBe("on");
      expect(await servers.turn(project, "tool", false)).toBe(true);
      expect(JSON.parse(readFileSync(file, "utf8")).mcp.servers.tool.disabled).toBe(true);
      expect(await servers.remove(project, "tool")).toBe(true);
      expect(servers.find(project, "tool")).toBeNull();
    }));

  test("an Agent Plugin is looked at, approved, turned off, and noticed when its files change", () =>
    inWorld(async (settings, world, row) => {
      const { packages } = settings;
      const from = join(world.home, "demo");
      const put = (path: string, text: string) => {
        mkdirSync(join(from, path, ".."), { recursive: true });
        writeFileSync(join(from, path), text);
      };
      put(".claude-plugin/plugin.json", JSON.stringify({ name: "demo", version: "1.2.0", mcpServers: { x: { command: "npx", args: ["-y", "x-mcp@latest"] } } }));
      put("skills/a/SKILL.md", "---\nname: a\ndescription: Does a\n---\nx\n");
      const found = await packages.look(from);
      if (found.is !== "one") throw new Error("not one");
      expect(packages.all).toEqual([]);
      await packages.approve(found.seen, [], false);
      expect(row("package demo")).toMatchObject({ label: "demo 1.2.0", help: "1 skill, 1 server", flip: { on: true } });
      packages.turn("demo", false);
      expect(row("package demo").flip!.on).toBe(false);
      await until("it is kept", () => packages.find("demo")?.state === "off");
      expect(await packages.set("demo", { updates_by_itself: true })).toBe(true);
      expect(await packages.unset("demo", "auto_update")).toBe(true);
      expect(await packages.remove("demo", false)).toBe(true);
      expect(row("package demo")).toBeUndefined();
    }));

  test("the limits of storage are kept, and a trim is counted first", () =>
    inWorld(async (settings, world, row) => {
      const { stored } = settings;
      await stored.read();
      expect(row("next").help).toBeTruthy();
      expect(row("session.storage.limit").control).toMatchObject({ at: "16GiB" });
      settings.set("session.storage.limit", "8GiB");
      settings.set("session.storage.trim_after_days", 0);
      await settings.read();
      expect(configOf(world).session.storage).toEqual({ limit: "8GiB", trim_after_days: 0 });
      stored.asksToTrim(null);
      await until("it is counted", () => !!stored.trimming?.report);
      expect(stored.trimming!.problem).toBeNull();
      stored.close();
      expect(stored.trimming).toBeNull();
    }));
});

describe("a plugin for Servo itself", () => {
  const about = {
    name: "deploys", from: "x", at: "", skills: [{ name: "deploys:roll-back" }],
    harness: { line: "node plugin.ts", can: ["commands_before", "turns"], tools: ["deploys"], commands: ["deploy"], canvases: ["Releases", "Hosts"], prompt: "Ask deploys.\n" },
  } satisfies Servo.PackageAbout;

  test("says what it runs, can do and adds before it is approved", () => {
    expect(runsOf(about, undefined, true)).toMatchObject([{ code: "node plugin.ts", warn: expect.stringMatching(/^It runs as you/) }]);
    expect(powersOf(about).map((it) => it.label)).toEqual(["See each command before it runs, and stop or change it", "Start turns, and ask models at your cost"]);
    expect(restOf(about).map((it) => [it.label, it.help])).toEqual([
      ["1 command for the model", "deploys"], ["1 slash command", "/deploy"], ["2 canvases", "Releases, Hosts"],
      ["A text that the model reads in every session", "“Ask deploys.”"], ["1 skill", "roll-back"],
    ]);
  });

  test("marks what another version can do that this one could not", () => {
    const before = { ...about, harness: { ...about.harness, can: ["turns" as const] } };
    expect(powersOf(about, before).map((it) => it.warn)).toEqual(["New", undefined]);
    expect(runsOf(about, before, true)[0]!.warn).toBeUndefined();
    expect(runsOf(about, { name: "deploys", from: "x", at: "" }, true)[0]!.warn).toMatch(/^New. It runs as you/);
  });
});
