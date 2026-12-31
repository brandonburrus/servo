import { mkdirSync, writeFileSync } from "node:fs";
import { expect, test } from "vitest";
import { type App, FIELD, inApp, wait } from "./app";
import { cramped, crooked, cutRings } from "./level";

const FILES = {
  "../.servo/automations/mornings.md": "---\ndescription: tell me what changed overnight\ncwd: ~/work\non:\n  - cron: \"0 9 * * 1-5\"\n---\nSay what changed since yesterday.\n",
  "../.servo/workflows/haiku/WORKFLOW.md": "---\nname: haiku\ndescription: write a haiku and judge it\n---\n\n# Compose\n\nWrite a haiku about the sea.\n\n# Judge\n\nSay whether it is one: {{Compose}}\n",
};
/** The commands that open a dialog, with the buttons in it that open another one. */
const ALL: [command: string, ...buttons: string[]][] = [
  ["permissions", "Add rule", "Check"], ["plugin"], ["automation"], ["goal"], ["memory"], ["usage"], ["mcp", "Add the first one"], ["workflows"], ["reflect"], ["github"], ["storage"],
];
/** Where to put a picture of each, to look at. */
const PICTURES = process.env.DIALOG_PICTURES;
/** How many rows of a list are opened. */
const ROWS = 4;

const areOpen = (app: App) => app.page.run(() => document.querySelectorAll("dialog[open]").length);
const stands = (app: App) => app.until("it stands still", () => !document.getAnimations().some((it) => it.playState === "running" && it.effect?.getTiming().iterations !== Infinity) && !document.querySelector("dialog .soon"));

// The scenes show few dialogs, with words of their own. Here Servo says what it says, and every kind of row is opened.
for (const half of [ALL.slice(0, 2), ALL.slice(2)]) {
  test(`what ${half.map(([it]) => `/${it}`).join(", ")} shows stands well, with its rows open and with the keyboard on each button`, () =>
    inApp({ mode: "auto", replies: [{ text: "Hello." }], files: FILES }, async (app) => {
      await app.send("Hi");
      await app.says("Hello.");
      const wrong: string[] = [];
      let n = 0;
      const look = async (name: string) => {
        await wait(150);
        await stands(app);
        if (PICTURES) {
          mkdirSync(PICTURES, { recursive: true });
          writeFileSync(`${PICTURES}/${String(n++).padStart(3, "0")} ${name.replace(/\W+/g, " ")}.png`, await app.page.picture());
        }
        // Without a key, no button shows that it has the focus.
        await app.page.press("Tab");
        for (const check of [cramped, crooked, cutRings]) wrong.push(...(await app.page.run(check)).map((it) => `${name}: ${it}`));
      };
      const rows = () => app.page.run(() => [...document.querySelectorAll<HTMLElement>("dialog[open] .mbt:not(:disabled)")].map((it) => ({ name: (it.querySelector<HTMLElement>(".mtext") ?? it).innerText.trim().split("\n")[0]!, opensHere: it.hasAttribute("aria-expanded") })));
      const visit = async (name: string, depth = 0) => {
        await look(name);
        for (const [at, row] of (await rows()).slice(0, ROWS).entries()) {
          await app.page.run((at) => document.querySelectorAll<HTMLElement>("dialog[open] .mbt:not(:disabled)")[at]?.click(), at);
          if (row.opensHere) await look(`${name} > ${row.name}`);
          else if (depth < 2) {
            await visit(`${name} > ${row.name}`, depth + 1);
            await app.click("dialog[open] .sback");
            await stands(app);
          }
        }
      };
      const shut = async () => {
        for (let tries = 0; (await areOpen(app)) && tries < 8; tries++) {
          await app.page.press("Escape");
          await wait(150);
        }
        expect(await areOpen(app)).toBe(0);
      };
      for (const [command, ...buttons] of half) {
        const open = async () => {
          await app.send(`/${command}`);
          await app.box("dialog[open]");
          await stands(app);
        };
        await open();
        await visit(command);
        await shut();
        for (const button of buttons) {
          await open();
          await app.click("dialog[open] button", button);
          await wait(300);
          await look(`${command}, ${button}`);
          await shut();
        }
      }
      expect(wrong).toEqual([]);
    }));
}
