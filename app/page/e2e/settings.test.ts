import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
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
    await app.page.type("workspace icons");
    await app.box("h1,h2", "Results");
    await app.box("div, span", "Workspace icons and colors");
    expect(readFileSync(app.world.config, "utf8")).toContain("permissions");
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
