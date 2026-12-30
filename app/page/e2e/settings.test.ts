import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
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
