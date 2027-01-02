import { readFileSync } from "node:fs";
import { expect, test } from "vitest";
import { type App, FIELD, inApp, look, wait } from "./app";

/** Servo takes this long for each answer here, so that only what the page does by itself comes sooner. */
const SLOW = 400;
/** What a person takes for at once, in milliseconds. */
const GOAL = 40;

const sample = (name: string) => readFileSync(new URL(`../src/host/samples/${name}`, import.meta.url));

type Answer = { at: number; frames: number; what: string };

/**
 * Runs in the page: note when the next click or key comes, and when a frame first has something new to see in the part
 * that `css` names. A word, an icon, and a bar of a skeleton are something, and an empty place or another ground is not.
 */
function looks(css: string) {
  const seen = () => {
    const moves = new Set(document.getAnimations().filter((it) => it.effect?.getTiming().iterations === Infinity).map((it) => (it.effect as KeyframeEffect).target));
    const all = new Set<string>();
    for (const part of document.querySelectorAll<HTMLElement>(css)) {
      for (const it of part.querySelectorAll<HTMLElement>("*")) {
        const isBar = it.matches(".sk i"), isIcon = it.tagName === "svg";
        const text = [...it.childNodes].filter((one) => one.nodeType === 3).map((one) => one.textContent!.trim()).join(" ").trim();
        if (!isBar && !isIcon && !text) continue;
        if (!isBar && moves.has(it)) continue;
        if (!it.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
        const { left, top, right, bottom } = it.getBoundingClientRect();
        if (right <= 0 || bottom <= 0 || left >= innerWidth || top >= innerHeight || right === left || bottom === top) continue;
        all.add(`${isBar ? "bar" : isIcon ? "icon" : text.slice(0, 40)} at ${Math.round(left / 8)},${Math.round(top / 8)}`);
      }
    }
    return all;
  };
  const own = window as never as { answer: Answer | null; begins: () => void };
  own.answer = null;
  const before = seen();
  own.begins = () => {
    removeEventListener("click", own.begins, true);
    removeEventListener("keydown", own.begins, true);
    const from = performance.now();
    let frames = 0;
    const look = () => {
      frames += 1;
      const at = performance.now() - from;
      const other = [...seen()].filter((it) => !before.has(it));
      if (other.length || at > 2000) own.answer = { at: Math.round(at), frames, what: other.slice(0, 4).join(" | ") };
      else requestAnimationFrame(look);
    };
    requestAnimationFrame(look);
  };
  // What a click or a key does is done in the listeners that come after this one.
  addEventListener("click", own.begins, true);
  addEventListener("keydown", own.begins, true);
}

/** Wait for the answers of Servo, which can be several after one another. */
const settles = () => wait(SLOW * 2.5);

/** What was too late, and all that was measured, for a test that fails. */
class Times {
  private readonly late: string[] = [];
  private readonly all: string[] = [];
  constructor(private readonly app: App) {}

  /** `where` has to show something new right after `act`. */
  async of(what: string, where: string, act: () => Promise<unknown>) {
    await this.app.page.run(looks, where);
    await act();
    const { at, frames, what: seen } = await this.app.until(`${what} shows something`, () => (window as never as { answer: Answer | null }).answer);
    const line = `${what}: ${at} ms, ${frames} frames (${seen || "nothing"})`;
    this.all.push(line);
    // A frame takes longer on a busy computer. What waits 20 ms is there within five of any length.
    if (at > GOAL && frames > 5) this.late.push(line);
    await settles();
  }
  async click(where: string, css: string, text?: string) {
    // The panel can still slide, and a click on where the button was would miss it.
    const at = await this.app.until(`${css} ${text ?? ""} stands still`, look, css, text ?? null, true);
    await this.app.page.move(at);
    await wait(100);
    await this.of(`a click on ${text ?? css}`, where, () => this.app.page.click(at));
  }
  press(what: string, where: string, ...keys: string[]) {
    return this.of(what, where, () => this.app.page.press(...keys));
  }
  /** Something of the menu bar, whose keys macOS takes before the page. */
  menu(name: string, where: string) {
    return this.of(`${name} in the menu bar`, where, async () => {
      await this.app.page.run(() => (window as never as { begins: () => void }).begins());
      this.app.shell.menu(name);
    });
  }
  holds() {
    if (process.env.TIMES) console.log(this.all.join("\n"));
    expect(this.late).toEqual([]);
  }
}

test("a click or a key shows something at once, however slow Servo is", { timeout: 120_000 }, () =>
  inApp({ replies: [{ text: "First answer." }, { text: "Second answer." }, { text: "Third answer." }], files: { "a.md": "# A\n", "src/b.ts": "const b = 1;\n", "c.pdf": sample("limits.pdf"), "d.csv": "key,plan\na,Free\n", "e.png": sample("dashboard.png") } }, async (app) => {
    const row = 'nav[aria-label="Sessions"] [data-id]';
    await app.send("One");
    await app.says("First answer.");
    await app.box(row, "The title");
    const first = await app.page.run((css) => document.querySelector<HTMLElement>(css)!.dataset.id!, row);
    app.shell.menu("new");
    await app.box("h2", "New session in work");
    await app.send("Two");
    await app.says("Second answer.");
    // Only the second one is read after this.
    await app.again();
    await app.says("Second answer.");
    app.shell.slow = SLOW;
    const times = new Times(app);
    await times.click("main", `[data-id="${first}"]`);
    await times.menu("search", ".pal");
    await times.press("a letter in the search", ".pal", "m");
    await app.page.press("Escape");
    await times.click(".rf-pages", ".rf-grid");
    await app.hover(".rf-pages .opt", "Workflows");
    await times.click(".at-foot", '[aria-label="Pin Workflows"]');
    await app.page.press("Escape");
    await times.click("main", ".at-foot button", "Workflows");
    await app.click('.nfind input');
    await times.press("a letter in the search of the sidebar", ".side1", "m");
    await app.page.press("Escape");
    for (const name of ["Automations", "Memory", "Reflection", "Usage"]) {
      await times.click(".rf-pages", ".rf-grid");
      await times.click("main", ".rf-pages .opt", name);
    }
    await times.click("main", `[data-id="${first}"]`);
    await times.click(".pop", "button", "More");
    await app.page.press("Escape");
    await times.click(".pop", "button", "Model");
    await app.page.press("Escape");
    await times.click("dialog", ".mic");
    await app.page.press("Escape");
    for (const tab of ["files", "changes", "inspector"]) await times.menu(tab, "body");
    await app.page.press("Escape");
    app.shell.menu("files");
    await settles();
    await times.click(".panel", ".nd", "src");
    await times.click(".panel", ".nd", "b.ts");
    for (const name of ["c.pdf", "d.csv", "e.png"]) await times.click(".panel", ".nd", name);
    for (const command of ["mcp", "goal"]) {
      await app.click(FIELD);
      await app.page.type(`/${command} `);
      await settles();
      await times.press(`/${command}`, "body", "Enter");
      await app.page.press("Escape");
      await settles();
    }
    await times.click(".pop", "nav button", "New");
    await times.click("main", '[role="menu"] .opt', "New Session");
    await app.page.type("Three");
    await times.press("sending", "main", "Enter");
    times.holds();
  }));

test("each page of the settings shows something at once, however slow Servo is", { timeout: 60_000 }, () =>
  inApp({}, async (app) => {
    const settings = await app.settings({ isOpen: false });
    settings.shell.slow = SLOW;
    const times = new Times(settings);
    settings.shell.shows("");
    await settings.box(".lb", "When Servo opens");
    const pages = '[aria-label="Settings pages"] button';
    const names = await settings.page.run((css) => [...document.querySelectorAll<HTMLElement>(css)].map((it) => it.innerText.trim()), pages);
    expect(names.length).toBeGreaterThan(10);
    const top = (css: string) => settings.page.run((css) => document.querySelector(css)!.getBoundingClientRect().top, css);
    const search = await top('input[aria-label="Search settings"]');
    for (const name of names.slice(1)) {
      // The list is longer than the window, and the owner scrolls it.
      await settings.page.run((css, name) => [...document.querySelectorAll<HTMLElement>(css)].find((it) => it.innerText.trim() === name)!.scrollIntoView({ block: "nearest" }), pages, name);
      await times.click(".sets", pages, name);
    }
    // What the window's buttons stand on doesn't scroll with it.
    expect(await settings.page.run((css) => document.querySelector(css)!.closest(".scroll")!.scrollTop, pages)).toBeGreaterThan(0);
    expect(await top('input[aria-label="Search settings"]')).toBe(search);
    times.holds();
  }));

test("each click on a canvas shows something at once, however slow Servo is", { timeout: 60_000 }, () =>
  inApp({ files: { "costs.html": '<title>Costs</title><h1>Costs</h1><img src="https://pictures.servo-test.invalid/a.png">' }, replies: [{ run: ["canvas show costs.html"] }, { text: "Here it is." }] }, async (app) => {
    await app.send("Show the costs");
    await app.says("Here it is.");
    await app.box(".cv.on iframe");
    app.shell.slow = SLOW;
    const times = new Times(app);
    await times.click("aside", ".cvb .wcm");
    await times.click("aside", '.cvb .sg[title="Draw"]');
    await times.click("aside", ".cvb button", "Done");
    await times.click("aside", ".cvb .tx", "1 site");
    await times.click("aside", ".cvo button", "Allow");
    await times.click("aside", 'aside button[aria-label="Close Costs"]');
    await times.click("aside", 'aside button[aria-label="Open a tab"]');
    await times.click("aside .segs", 'aside .pop [role="menuitem"]', "Costs");
    await app.click('aside button[aria-label="Close Costs"]');
    await settles();
    await times.click("aside", ".cvk");
    times.holds();
  }));
