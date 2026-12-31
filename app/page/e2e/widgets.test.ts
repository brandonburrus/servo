import { execFileSync } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "vitest";
import { SERVO } from "../test/world";
import { type App, inApp } from "./app";

const LINE = '[role="group"][aria-label="clock, a widget"]';
// A widget runs only where a sandbox holds it.
const config = { sandbox: {} };
const MANIFEST = { about: "Which time it is", run: ["python3", "main.py"], line: "above_field", entry: true, page: "Times", command: { name: "times", about: "Look at the times" } };
const PROGRAM = `import json, sys
for line in sys.stdin:
    event = json.loads(line)
    method = event["method"]
    if method == "tick":
        print(json.dumps({"method": "show", "params": {
            "line": [["ten past nine  ", {"button": "Ask why", "fill": "Why is it so late?"}, {"button": "Skip", "press": "skip"}]],
            "entry": [{"text": "21:10", "color": "dim"}],
            "page": {"summary": "two times", "rows": [
                {"id": "a", "row": ["Here  ", "21:10"], "detail": [["Local time"]]},
                {"id": "b", "row": ["There  ", "09:10"], "detail": [["Far away"]], "button": {"button": "Ask", "fill": "What about there?"}}]}}}), flush=True)
    if "id" in event:
        answer = {"text": "Skipped an hour"} if method == "press" else {}
        print(json.dumps({"id": event["id"], "result": answer}), flush=True)
    if method == "shutdown":
        break
`;
/** Put the widget where Servo keeps the owner's. */
function make(app: App, name = "clock", program = PROGRAM) {
  const at = join(app.world.home, ".servo/widgets", name);
  mkdirSync(at, { recursive: true });
  writeFileSync(join(at, "widget.json"), JSON.stringify(MANIFEST));
  writeFileSync(join(at, "main.py"), program);
}
const toWidgets = (settings: App) => settings.click('[aria-label="Settings pages"] button', "Widgets");
async function turnOn(settings: App, name = "clock") {
  await settings.click(`button[aria-label="Look at it ${name}"]`);
  await settings.click("dialog[open] button", "Turn it on");
  await settings.gone("dialog[open]");
  await settings.box(`button[role="switch"][aria-label="${name}"][aria-checked="true"]`);
}

test("a widget is looked at and turned on in the settings, and shows in the window at once", () =>
  inApp({ config, replies: [{ text: "Hello." }] }, async (app) => {
    make(app);
    await app.send("Hi");
    await app.says("Hello.");
    const settings = await app.settings();
    await toWidgets(settings);
    await settings.click('button[aria-label="Look at it clock"]');
    await settings.box("dialog[open]", "Turn on clock?");
    await settings.click("dialog[open] button", "Show the program");
    await settings.until("the program is there", () => !!document.querySelector<HTMLElement>("dialog[open] code")?.innerText.includes("import json, sys"));
    await settings.click("dialog[open] button", "Back");
    await settings.click("dialog[open] button", "Keep it off");
    await settings.gone("dialog[open]");
    expect(await app.isThere(LINE)).toBe(false);
    await turnOn(settings);

    await app.box(LINE, "clock");
    await app.until("it says the time", (css) => !!document.querySelector<HTMLElement>(css)?.innerText.includes("Ten past nine"), LINE);
    await app.box('.wge[title="clock, a widget"]', "21:10");
    await app.click(`${LINE} button`, "Ask why");
    await expect.poll(async () => (await app.field()).text).toBe("Why is it so late?");
    await app.click(`${LINE} button`, "Skip");
    await app.until("it says what the widget answers", () => document.body.innerText.includes("Skipped an hour"));

    // It moves, and goes with its switch.
    const above = (await app.box(LINE)).top;
    await settings.click('button[aria-label^="clock: "]');
    await settings.click('.fmenu .opt', "Below the message field");
    await app.until("it is below", (css, top) => (document.querySelector(css)?.getBoundingClientRect().top ?? 0) > top, LINE, above + 40);
    await settings.click('button[role="switch"][aria-label="clock"]');
    await app.gone(LINE);
    await settings.click('button[role="switch"][aria-label="clock"]');
    await app.box(LINE);

    // Its program is deleted only after a question.
    await settings.click('button[aria-label="Remove clock"]');
    await settings.click("dialog[open] button", "Remove");
    await settings.gone("dialog[open]");
    await app.gone(LINE);
    expect(existsSync(join(app.world.home, ".servo/widgets/clock"))).toBe(false);
  }));

test("the page of a widget stands in a tab, which its command opens", () =>
  inApp({ config, replies: [{ text: "Hello." }] }, async (app) => {
    make(app);
    const settings = await app.settings();
    await toWidgets(settings);
    await turnOn(settings);
    await app.send("Hi");
    await app.says("Hello.");
    await app.box(LINE);
    await app.send("/times");
    await app.box("aside .wgf", "Here");
    await app.box("aside .segs .sg", "Times");
    await app.box("aside .wgx", "Local time");
    await app.click("aside .wgf", "There");
    await app.box("aside .wgx", "Far away");
    await app.page.press("Up");
    await app.box("aside .wgx", "Local time");
    await app.page.press("Down");
    await app.click("aside .wgx button", "Ask");
    await expect.poll(async () => (await app.field()).text).toBe("What about there?");
    // Without the widget, the panel shows something else.
    await settings.click('button[role="switch"][aria-label="clock"]');
    await app.gone("aside .wgf");
    await app.box("aside .segs .sg", "Files");
  }));

test("a widget that the model made is on only after a yes to what it does", () =>
  inApp({
    config,
    files: { "w/clock/widget.json": JSON.stringify(MANIFEST), "w/clock/main.py": PROGRAM },
    replies: [{ run: ["widget add w/clock"] }, { text: "I will change it." }, { run: ["widget add w/clock"] }, { text: "It is on." }],
  }, async (app) => {
    await app.send("Make a widget with the time");
    await app.until("the question is there", () => document.body.innerText.includes("Turn on clock?"));
    await app.box(".wgs", "Ten past nine");
    await app.click("button", "Show the program");
    await app.until("the program is there", () => document.body.innerText.includes("import json, sys"));
    await app.click("button", "Back");
    await app.box(".wgs", "Ten past nine");
    await app.click(".askb button", "No");
    await app.says("I will change it.");
    expect(await app.isThere(LINE)).toBe(false);
    await app.send("/widgets new the time");
    await app.box(".sym .syo", "The time");
    expect(await app.isThere(".sym .syo.on")).toBe(false);
    await app.click(".askb button", "Turn it on");
    await app.says("It is on.");
    await app.box(LINE);
    // The message that asked for it has it too, and leads to where it is turned off.
    await app.box(".sym .syo.on .syw", "Ten past nine");
    await app.box(".sym button.sys", "On");
    await app.until("it says how to turn it off", () => document.body.innerText.includes("You can turn it off in Settings"));
  }));

test("a stored session shows its widgets, and its time stays as it was", () =>
  inApp({ config, replies: [{ text: "Hello." }] }, async (app) => {
    make(app);
    const settings = await app.settings();
    await toWidgets(settings);
    await turnOn(settings);
    await app.send("Hi");
    await app.says("Hello.");
    await app.box(LINE);
    const row = 'nav[aria-label="Sessions"] [data-id]';
    await app.box(row, "The title");
    const { env, project } = app.world;
    // Without what changes while it runs.
    const listed = () => {
      const { running: _, ...it } = JSON.parse(execFileSync(SERVO!, ["session", "ls", "--json"], { cwd: project, env, encoding: "utf8" }));
      return it as object;
    };
    // The end of its turn is stored a moment after the reply shows.
    await expect.poll(listed).toMatchObject({ title: "The title", status: "idle" });
    const before = listed();
    await app.again();
    await app.click(row);
    await app.says("Hello.");
    await app.box(LINE);
    expect(listed()).toEqual(before);
  }));

test("the command stays in the message that asks for a widget, and the model reads what comes after it", () =>
  inApp({ config, replies: [{ text: "I make one." }] }, async (app) => {
    await app.send("/widgets new the time in Tokyo");
    await app.says("I make one.");
    await app.box(".sym header", "/widgets new");
    await app.box(".sym .syt", "The time in Tokyo");
    // As it was stored.
    await app.again();
    await app.click('nav[aria-label="Sessions"] [data-id]');
    await app.box(".sym header", "/widgets new");
    await app.box(".sym .syt", "The time in Tokyo");
    const [asked] = app.world.requests();
    expect(asked).toContain("the time in Tokyo");
    expect(asked).not.toContain("/widgets new the time");
  }));

test("New widget begins a message in the main window", () =>
  inApp({ config }, async (app) => {
    const settings = await app.settings();
    await toWidgets(settings);
    await settings.click("button", "New widget");
    await expect.poll(async () => (await app.field()).text).toMatch(/widget/);
    expect((await app.field()).hasFocus).toBe(true);
  }));
