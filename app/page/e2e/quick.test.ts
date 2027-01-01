import { mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { FIELD, inApp } from "./app";
import { until } from "../test/world";

const value = () => document.querySelector<HTMLTextAreaElement>(".quick textarea")!.value;

test("the quick window starts a session, and the menu shows it", () =>
  inApp({ replies: [{ text: "Made.", pause: 1.5 }] }, async (app) => {
    await app.click(FIELD);
    await app.page.type("Half a thought");
    const panel = await app.panel("quick");
    // It has the keyboard without a click.
    await panel.until("the field has the keyboard", () => document.activeElement?.tagName === "TEXTAREA");
    await panel.page.type("Make a thing");
    await panel.page.press("Enter");
    await panel.gone(".quick");
    expect(app.shell.asked).not.toContain("show");
    expect((await app.field()).text).toBe("Half a thought");
    panel.shell.emit("opens", "menu");
    await panel.box(".bmenu h2", "Working");
    expect(app.shell.bar).toBe("working");
    await panel.gone(".bmenu h2");
    expect(app.shell.bar).toBe("");
    await panel.click(".bmenu .opt", "Open Servo");
    await panel.gone(".bmenu");
    await until("the window shows", () => app.shell.asked.includes("show"));
    // Nothing of it is left for a moment when it opens next.
    await until("the panel is hidden", () => panel.shell.asked.at(-1) === "quick_hide");
    expect(panel.shell.asked.at(-2)).toBe("no glass");
    panel.shell.emit("opens", "quick");
    await panel.box(".quick");
    expect(await panel.page.run(value)).toBe("");
  }));

test("Escape closes the list first, then the quick window, and what was typed stays", () =>
  inApp({}, async (app) => {
    const panel = await app.panel("quick");
    await panel.box(".qto .tx", "New session in");
    await panel.page.type("Make a thing");
    await panel.page.press("Down");
    await panel.box(".qlist h2", "A new session in");
    await panel.until("a row has the keyboard", () => document.activeElement?.classList.contains("opt"));
    await panel.page.press("Escape");
    await panel.until("the field has the keyboard", () => document.activeElement?.tagName === "TEXTAREA");
    await panel.page.press("Escape");
    await panel.gone(".quick");
    panel.shell.emit("opens", "quick");
    await panel.box(".quick");
    expect(await panel.page.run(value)).toBe("Make a thing");
  }));

test("a folder and text of other apps open the quick window with them", () =>
  inApp({ replies: [{ text: "Made." }] }, async (app) => {
    const panel = await app.panel("quick");
    const isClosed = async () => {
      await panel.page.press("Escape");
      await panel.gone(".quick");
    };
    const shows = (text: string) =>
      panel.until(`it shows ${text}`, (text) => !!document.querySelector<HTMLElement>(".quick:not([hidden])")?.innerText.replace(/\n+/g, "\n").includes(text), text);
    await isClosed();
    const other = join(app.world.home, "reports");
    mkdirSync(other);
    writeFileSync(join(other, ".mcp.json"), JSON.stringify({ mcpServers: { one: { command: "true" } } }));
    app.shell.brings({ folder: other });
    await shows("New session in\nreports");
    await shows("reports is new to Servo");
    expect(await panel.page.run(() => document.querySelector<HTMLTextAreaElement>(".quick textarea")!.placeholder)).toBe("What should Servo do here?");
    await isClosed();
    // Nothing was typed for it, so it is not there the next time.
    panel.shell.emit("opens", "quick");
    await panel.box(".quick");
    expect(await panel.page.run(() => document.querySelector<HTMLElement>(".quick")!.innerText)).not.toContain("reports");
    await isClosed();
    app.shell.brings({ text: { text: "Names are cut off", from: "Notes" } });
    await shows("Text from Notes");
    await panel.click(".qtq button");
    await panel.gone(".qtq");
    app.shell.brings({ text: { text: "Names are cut off", from: "Notes" } });
    await shows("Names are cut off");
    await panel.page.type("Fix it");
    await panel.page.press("Enter");
    await panel.gone(".quick");
    panel.shell.emit("opens", "quick");
    await panel.box(".quick");
    await panel.gone(".qtq");
    // What is brought while a message is on its way stays when that has gone.
    panel.shell.holds = true;
    await panel.page.type("Slow one");
    await panel.page.press("Enter");
    app.shell.brings({ text: { text: "The next thing", from: "Mail" } });
    await shows("Text from Mail");
    panel.shell.lets();
    await panel.until("the field is free", () => document.querySelector<HTMLTextAreaElement>(".quick textarea")!.value === "");
    await shows("Text from Mail");
  }));

test("a shortcut is recorded in the quick window, and one of macOS is refused", () =>
  inApp({}, async (app) => {
    const panel = await app.panel("quick");
    const press = (code: string, altKey: boolean) => panel.page.run((code, altKey) => {
      document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", { code, key: code, metaKey: true, altKey, bubbles: true, cancelable: true }));
    }, code, altKey);
    await panel.click(".keyrec");
    await press("Space", false);
    await panel.until("it says why not", () => document.querySelector<HTMLElement>(".quick")!.innerText.includes("macOS already uses ⌘Space"));
    await press("KeyS", true);
    await panel.gone(".keyrec");
    expect(app.shell.look.quick).toBe("Alt+Cmd+KeyS");
    panel.shell.emit("opens", "menu");
    await panel.box(".bmenu .opt", "Quick window");
    expect(await panel.page.run(() => document.querySelector<HTMLElement>(".bmenu")!.innerText)).toContain("⌥⌘S");
  }));
