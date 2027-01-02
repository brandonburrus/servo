import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { ACTIONS, followsKeys, hint, holderOf, isBare, isKeyOf, isOfApp, keyFor, withHint, withKey } from "../src/model/keys";
import { NEW_HOOK, draftOf as hookDraft, isSame, lineOf, wordsOf, writtenOf } from "../src/model/own-hooks";
import { NEW_SKILL, draftOf as skillDraft } from "../src/model/own-skills";
import { menuKeyOf } from "../src/model/shortcut";
import { type Row, pagesOf } from "../src/model/pages";
import { Settings } from "../src/model/settings";
import { colorsOf, freshened, wantsWhite } from "../src/model/themes";
import { projectGroups } from "../src/model/work-pages";
import { NodeHost, SERVO, World, until } from "./world";

describe("the shortcuts", () => {
  test("are those of the menus in the shell", () => {
    const menu = readFileSync(new URL("../../shell/src/mac/menu.rs", import.meta.url), "utf8");
    const list = menu.slice(menu.indexOf("const ACTIONS"), menu.indexOf("];", menu.indexOf("const ACTIONS:") + 60));
    const there = [...list.matchAll(/\(\s*"([\w-]+)",\s*"[^"]+",\s*(?:Some\("([^"]+)"\)|None),?\s*\)/g)].map(([, id, usual]) => [id, usual]);
    expect(there).toEqual(ACTIONS.flatMap((it) => it.actions).filter((it) => !it.isOfPage).map((it) => [it.id, it.usual]).sort((one, other) => there.findIndex(([id]) => id === one[0]) - there.findIndex(([id]) => id === other[0])));
    for (const [id] of there) expect(menu).toContain(`action("${id}")`);
  });
  test("one that is taken moves, and its old holder has none", () => {
    expect(holderOf({}, "Cmd+KeyK", "new")).toEqual({ name: "Search everything", id: "search" });
    expect(holderOf({}, "Cmd+KeyC", "new")).toEqual({ name: "Copy", id: null });
    const keys = withKey({}, "new", "Cmd+KeyK")!;
    expect(keys).toEqual({ new: "Cmd+KeyK", search: null });
    expect([keyFor({ keys }, "new"), keyFor({ keys }, "search"), keyFor({ keys }, "stop")]).toEqual(["Cmd+KeyK", null, "Cmd+Period"]);
    // What is as it is by itself is not kept.
    expect(withKey({ keys }, "search", "Cmd+KeyK")).toEqual({ new: null });
    expect(withKey({ keys: { new: null } }, "new", "Cmd+KeyN")).toBeNull();
  });
  test("leave the keys alone that text is written with", () => {
    expect(["KeyA", "Shift+KeyA", "Alt+KeyA", "Alt+Shift+KeyA"].every(isBare)).toBe(true);
    expect(["Cmd+KeyA", "Ctrl+KeyA", "Ctrl+Alt+KeyA"].some(isBare)).toBe(false);
  });
  test("go by the letter on the key, and leave out what the menus can not have", () => {
    const press = (code: string, keyCode?: number) => menuKeyOf({ code, keyCode, ctrlKey: false, altKey: false, shiftKey: false, metaKey: true });
    // On a French keyboard, A is where Q is on an American one.
    expect([press("KeyQ", 65), press("KeyN"), press("Digit1", 49), press("IntlBackslash", 192), press("MetaLeft")]).toEqual(["Cmd+KeyA", "Cmd+KeyN", "Cmd+Digit1", null, null]);
  });
  test("show in hints as the owner has them, and ones with ⌃ leave the terminal", () => {
    const press = (code: string) => ({ code, ctrlKey: true, altKey: false, shiftKey: false, metaKey: false });
    expect([hint("new"), withHint("Stop", "stop")]).toEqual(["⌘N", "Stop  ⌘."]);
    expect([isOfApp(press("Backquote"), true), isOfApp(press("KeyU"), true)]).toEqual([true, false]);
    // The page hears this one itself, and a shell has its own use for it.
    expect([isKeyOf("dictate", press("KeyT")), isOfApp(press("KeyT"), true)]).toEqual([true, false]);
    followsKeys(() => ({ keys: { dictate: null, usage: "Ctrl+KeyU", terminal: null, stop: null } }));
    expect([isOfApp(press("Backquote"), true), isOfApp(press("KeyU"), true)]).toEqual([false, true]);
    expect(isKeyOf("dictate", press("KeyT"))).toBe(false);
    expect([hint("usage"), withHint("Stop", "stop")]).toEqual(["⌃U", "Stop"]);
    followsKeys(() => ({}));
  });
});

describe("a hook", () => {
  test("is found again in the order that Servo writes it", () => {
    expect(isSame({ event: "turn_end", args: ["a"] }, { args: ["a"], event: "turn_end" })).toBe(true);
    expect([isSame({ args: ["a"] }, { args: ["b"] }), isSame({ a: 1 }, { a: 1, b: 2 }), isSame([], {})]).toEqual([false, false, false]);
  });
  test("is a program and its words, as they are typed", () => {
    expect(wordsOf(`/bin/say "two words" 'a "b"' c\\ d ""`)).toEqual(["/bin/say", "two words", 'a "b"', "c d", ""]);
    expect(wordsOf('/bin/say "open')).toBeNull();
    const args = ["two words", 'a "b" \\', "", "plain"];
    expect(wordsOf(lineOf({ event: "turn_end", type: "command", command: "/bin/say", args }))).toEqual(["/bin/say", ...args]);
  });
  test("is whole with a full path, or an address that is safe", () => {
    const of = (line: string, type: "command" | "http" = "command") => writtenOf({ ...NEW_HOOK, type, line }, null);
    expect(of("./check.sh")).toBeNull();
    expect(of("/opt/check.sh --all")).toEqual({ event: "tool_before", type: "command", command: "/opt/check.sh", args: ["--all"] });
    expect([of("http://example.com", "http"), of("http://localhost.evil.com", "http")]).toEqual([null, null]);
    expect(of("http://localhost:8080/hook", "http")).toMatchObject({ url: "http://localhost:8080/hook" });
  });
  test("keeps what its form does not show", () => {
    const old = { event: "turn_end", type: "http" as const, url: "https://a.example/x", headers: { "X-Key": { env: "KEY" } }, timeout_s: 5 };
    expect(writtenOf(hookDraft(old), old)).toEqual(old);
  });
});

describe("the colors of a theme", () => {
  const file = (app: Record<string, string>, more: object = {}) => colorsOf({ name: "mine", app, ...more } as never);
  test("without any of the app's own follow from the page and the text of the terminal", () => {
    const colors = file({}, { page: "#101a15", roles: { prose: "#dfe8df", accent: "#8fc26a", session: "#ff99cc" } });
    expect(colors).toMatchObject({ "--base": "#101a15", "--ink": "#dfe8df", "--accent": "#8fc26a", "--session": "#ff99cc", "--btn": "#8fc26a", "--on": "#000000" });
    for (const at of ["--pane", "--up", "--msg", "--hair", "--sb-side", "--pn-side"]) expect(colors[at]).toBeTruthy();
  });
  test("give agents the color that they have in the terminal", () => {
    expect(file({}, { roles: { agent: "#aa88ee" } })).toMatchObject({ "--agent": "#aa88ee" });
    expect(file({})["--agent"]).toBeUndefined();
  });
  test("give each sidebar, the field, code and the terminal their own", () => {
    const colors = file({
      "sidebar.background": "#243b5a", "sidebar.text": "#ffe3c2", "panel.background": "#122d30", "field.lights": "#c6f08d", "code.background": "#0a1d20", "terminal.bright_black": "#445566",
    });
    expect(colors).toMatchObject({ "--sb-side": "#243b5a", "--sb-ink": "#ffe3c2", "--pn-side": "#122d30", "--fb-cy": "#c6f08d", "--cd-ground": "#0a1d20", "--tm-bright-black": "#445566" });
    expect(colors["--pn-ink"]).toBeUndefined();
    expect(colors["--base"]).toBeUndefined();
  });
  test("have words on a button that can be read", () => {
    expect([wantsWhite("#3f6b2f"), wantsWhite("#f2a65a"), file({ button: "#3f6b2f" })["--on"]]).toEqual([true, false, "#ffffff"]);
  });
  test("are read again when a file changed, and stay while it can't be used", () => {
    const chosen = { dark: { name: "mine", colors: file({ accent: "#111111" }) } };
    const now = (more: object) => freshened(chosen, [{ name: "mine", ...more } as never]);
    expect(now({ app: { accent: "#111111" } })).toBeNull();
    expect(now({ app: {}, error: "sets accent" })).toBeNull();
    expect(now({ app: { accent: "#222222" } })!.dark!.colors["--accent"]).toBe("#222222");
  });
});

describe.skipIf(!SERVO)("with Servo", { timeout: 60_000 }, () => {
  const inWorld = (run: (settings: Settings, world: World, row: (id: string) => Row) => Promise<void>) =>
    World.with([], "auto", async (world) => {
      const settings = new Settings(new NodeHost(SERVO!, world.env, join(world.home, "settings")));
      try {
        await settings.start();
        await until("they are read", () => settings.isRead && !!settings.skills.of(null) && !!settings.themes.all);
        await run(settings, world, (id) =>
          pagesOf(settings, { lights: "none", theme: "system" }, () => {}).flatMap((it) => it.groups.flatMap((group) => group.rows)).find((it) => it.id === id)!);
      } finally {
        await settings.server.leave();
      }
    });
  const configOf = (world: World) => JSON.parse(readFileSync(join(world.home, ".servo/config.json"), "utf8"));

  test("a skill is made, changed and deleted", () =>
    inWorld(async (settings, world, row) => {
      const { skills } = settings;
      const file = join(world.home, ".servo/skills/release-notes/SKILL.md");
      await skills.save(null, { ...NEW_SKILL, name: "release-notes", about: "Writes notes.", text: "Read the log." }, null);
      expect(readFileSync(file, "utf8")).toContain("Read the log.");
      const text = await skills.text(null, skills.of(null)!.find((it) => it.name === "release-notes")!.path);
      expect(skillDraft(text)).toMatchObject({ about: "Writes notes.", starts: "both", text: expect.stringContaining("Read the log.") });
      await skills.save(null, { ...skillDraft(text), starts: "owner" }, text);
      expect(row("skill release-notes")).toMatchObject({ text: "Only you", act: { name: "Edit" } });
      // Somebody else changed the file meanwhile.
      await expect(skills.save(null, skillDraft(text), text)).rejects.toThrow();
      await skills.remove(null, await skills.text(null, text.skill.path));
      expect(existsSync(file)).toBe(false);
      expect(row("skill release-notes")).toBeUndefined();
    }));

  test("Servo takes the hooks and the texts as they are written", () =>
    inWorld(async (settings, world) => {
      const hook = writtenOf({ ...NEW_HOOK, line: "/usr/bin/true --all", seconds: 5 }, null)!;
      settings.set("hooks.handlers", [hook] as never);
      settings.set("session.output_instructions", "Be short.");
      settings.set("auto_merge.limits.fixes", 7);
      settings.set("checkpoints.max_history", 20);
      settings.set("worktree.default_prefix", "");
      await settings.read();
      for (const key of ["hooks.handlers", "session.output_instructions", "auto_merge.limits.fixes", "checkpoints.max_history", "worktree.default_prefix"]) expect([key, settings.refusal(key)]).toEqual([key, undefined]);
      expect(configOf(world)).toMatchObject({ hooks: { handlers: [hook] }, session: { output_instructions: "Be short." }, auto_merge: { limits: { fixes: 7 } } });
    }));

  test("theme files are offered by their side, and a broken one says why", () =>
    inWorld(async (settings, world, row) => {
      const at = join(world.home, ".servo/themes");
      mkdirSync(at, { recursive: true });
      writeFileSync(join(at, "harbor.json"), JSON.stringify({ extends: "dark", page: "#0f1824", app: { sidebar: { background: "#243b5a" }, panel: "#122d30" } }));
      writeFileSync(join(at, "paper.json"), JSON.stringify({ extends: "light", app: { window: "cream" } }));
      await settings.themes.read();
      const choices = (side: string) => (row(`theme ${side}`).control as { choices: { id: string }[] }).choices.map((it) => it.id);
      expect([choices("dark"), choices("light")]).toEqual([["servo", "dark-high-contrast", "harbor"], ["servo", "light-high-contrast"]]);
      expect(colorsOf(settings.themes.all!.find((it) => it.name === "harbor")!)).toMatchObject({ "--base": "#0f1824", "--sb-side": "#243b5a", "--pn-side": "#122d30" });
      expect(row("theme file paper")).toMatchObject({ isWarning: true, help: expect.stringContaining("cream") });
    }));

  test("a project says what holds for it, and the rest is the owner's", () =>
    inWorld(async (settings, world) => {
      const { projects } = settings;
      writeFileSync(join(world.project, ".servo.json"), "{}");
      execFileSync(SERVO!, ["trust", "grant"], { cwd: world.project, env: world.env, stdio: "ignore" });
      await projects.read(world.project);
      projects.set(world.project, "permissions.mode", "manual");
      projects.set(world.project, "budgeting.limits.cost", 3);
      await projects.read(world.project);
      expect([projects.refusal(world.project), projects.refusal(world.project, "permissions.mode"), projects.refusal(world.project, "budgeting.limits.cost")]).toEqual([undefined, undefined, undefined]);
      expect(JSON.parse(readFileSync(join(world.project, ".servo.json"), "utf8"))).toMatchObject({ permissions: { mode: "manual" }, budgeting: { limits: { cost: 3 } } });
      const row = (id: string) => projectGroups(settings, world.project).flatMap((it) => it.rows).find((it) => it.id === id)!;
      expect([row("permissions.mode").control, row("budgeting.limits.cost").control]).toMatchObject([{ at: "manual" }, { at: 3 }]);
      projects.set(world.project, "permissions.mode", null);
      await projects.read(world.project);
      expect(row("permissions.mode").control).toMatchObject({ at: "same" });
    }));
});
