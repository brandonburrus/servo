import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { SERVO } from "../test/world";
import { inApp } from "./app";

test("the settings show their pages, and keep what is chosen", () =>
  inApp({}, async (app) => {
    await app.openSettings();
    await app.click('[aria-label="Settings pages"] button', "Appearance");
    await app.click('[aria-label="Theme"] button', "Dark");
    await expect.poll(() => app.shell.look.theme).toBe("dark");
    await app.box('[aria-label="Theme"] button[aria-pressed="true"]', "Dark");
    await app.click('[aria-label="Settings pages"] button', "Permissions");
    await app.box("h1,h2", "Permissions");
    await app.click('input[aria-label="Search settings"]');
    await app.page.type("file tree");
    await app.box("h1,h2", "Results");
    await app.box("div, span", "File tree");
    await app.click('[aria-label="File tree"] button', "Left");
    await expect.poll(() => app.shell.look.tree).toBe("left");
    expect(readFileSync(app.world.config, "utf8")).toContain("permissions");
  }));

test("a shortcut is given to something else, and a theme file colors every window", () =>
  inApp({}, async (app) => {
    const themes = join(app.world.home, ".servo/themes");
    mkdirSync(themes, { recursive: true });
    const theme = (side: string) => writeFileSync(join(themes, "harbor.json"), JSON.stringify({ extends: "dark", app: { sidebar: { background: side }, panel: "#122d30" } }));
    theme("#243b5a");
    const settings = await app.settings();
    await settings.click('[aria-label="Settings pages"] button', "Shortcuts");
    await settings.click('[aria-label="New session"] button');
    await settings.page.press("Meta", "k");
    await settings.click("button", "Move");
    await expect.poll(() => app.shell.look.keys).toEqual({ new: "Cmd+KeyK", search: null });
    await settings.click('[aria-label="Settings pages"] button', "Appearance");
    await settings.click('[aria-label="In dark mode"] button');
    await settings.click("button", "Harbor");
    await expect.poll(() => app.shell.look.themes?.dark?.name).toBe("harbor");
    expect(app.shell.look.themes!.dark!.colors).toMatchObject({ "--sb-side": "#243b5a", "--pn-side": "#122d30" });
    // It was changed in an editor, and the owner comes back.
    theme("#5a2443");
    app.shell.menu("active");
    await expect.poll(() => app.shell.look.themes!.dark!.colors["--sb-side"]).toBe("#5a2443");
  }));

// The switch comes with a branch of its own.
const HAS_SWITCH = readFileSync(new URL("../src/model/pages.ts", import.meta.url), "utf8").includes("Show terminal sessions");
test.skipIf(!HAS_SWITCH)("the switch for terminal sessions shows and hides them in the main window", () =>
  inApp({ replies: [{ text: "Of the app." }, { text: "Of the terminal." }] }, async (app) => {
    const row = 'nav[aria-label="Sessions"] [data-id]';
    await app.send("In the app");
    await app.says("Of the app.");
    await app.until("the session is listed", (css) => document.querySelectorAll(css).length === 1, row);
    const { env, project } = app.world;
    execFileSync(SERVO!, ["run", "In a terminal"], { cwd: project, env, stdio: "ignore" });
    // The app hears of a session that `servo run` left behind when it opens.
    await app.again();
    const settings = await app.settings();
    const toggle = 'button[role="switch"][aria-label="Show terminal sessions"]';
    await app.until("only the app's own is listed", (css) => document.querySelectorAll(css).length === 1, row);
    await settings.box(`${toggle}[aria-checked="false"]`);
    for (const [is, sessions] of [["true", 2], ["false", 1], ["true", 2]] as const) {
      await settings.click(toggle);
      await settings.box(`${toggle}[aria-checked="${is}"]`);
      await app.until(`${sessions} sessions are listed`, (css, n) => document.querySelectorAll(css).length === n, row, sessions);
    }
    await app.again();
    await app.until("it is kept", (css) => document.querySelectorAll(css).length === 2, row);
  }));

test("the browser is turned off and on, and forgets what the owner takes back", () =>
  inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    const { home, project } = app.world;
    const servo = join(home, ".servo");
    const grants = join(servo, "grants.json");
    const own = join(servo, "browser/chromium", `project-${createHash("sha256").update(project).digest("hex").slice(0, 32)}`);
    mkdirSync(join(own, "Cache"), { recursive: true });
    writeFileSync(join(own, "Cache/data"), "x".repeat(3e6));
    writeFileSync(join(own, "History"), "x".repeat(1e6));
    writeFileSync(grants, JSON.stringify({ projects: { [project]: { sites: ["a.example"], site_dates: { "a.example": "2026-12-02T09:00:00Z" } } } }));
    await app.send("Hello");
    await app.says("Hello.");
    await app.click('button[aria-label="Show the side panel"]');
    await app.click('aside button[aria-label="Open a tab"]');
    await app.click('aside .pop [role="menuitem"]', "Browser");
    await app.box('[aria-label="Show"] button.sg', "Browser");

    const settings = await app.settings();
    await settings.click('[aria-label="Settings pages"] button', "Browser");
    const toggle = 'button[role="switch"][aria-label="Browser"]';
    await settings.click(toggle);
    await settings.box(`${toggle}[aria-checked="false"]`);
    await app.until("the tab is gone", () => ![...document.querySelectorAll('[aria-label="Show"] button.sg')].some((it) => it.textContent === "Browser"));
    await settings.click(toggle);
    await app.box('[aria-label="Show"] button.sg', "Browser");

    await settings.box(".hp", "1 site allowed");
    await settings.click(".srow button", "Show");
    await settings.box(".hp", "Since Dec 2");
    await settings.click('button[aria-label="Remove a.example"]');
    await settings.box(".lb", "No sites yet");
    await expect.poll(() => readFileSync(grants, "utf8")).not.toContain("a.example");
    await settings.click("button", "Clear…");
    await settings.click("dialog button", "Clear 4.0 MB");
    await settings.until("nothing is left to clear", () => !document.querySelector("dialog") && !document.body.textContent!.includes("Clear everything"));
    expect(existsSync(own)).toBe(false);
  }));
