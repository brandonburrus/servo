import { expect, test } from "vitest";
import { type App, FIELD, inApp, wait } from "./app";

const SHOWS = ".tscr";
const TAB = 'aside [aria-label="Terminals"] .tbn';

/** Open the terminal as the menu does, and wait for its prompt. */
async function terminal(app: App) {
  app.shell.menu("terminal");
  await app.box(SHOWS);
  await prompts(app, 1);
}
/** What the shell printed so far, as a program would read it. */
const printed = (app: App) => app.shell.printed.join("").replace(/\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b\[[\d;?]*[a-zA-Z]/g, "");
async function until(what: string, is: () => boolean) {
  const giveUp = Date.now() + 10_000;
  while (!is()) {
    if (Date.now() > giveUp) throw new Error(`never: ${what}`);
    await wait(20);
  }
}
async function prompts(app: App, count: number) {
  await until(`prompt ${count}`, () => app.shell.printed.join("").split("\x1b]133;A").length > count);
  await app.frames(3);
}
async function runs(app: App, line: string, count: number) {
  await app.page.type(line);
  await app.page.press("Enter");
  await prompts(app, count);
}
/** The middle of a row, near its start. */
async function row(app: App, n: number, x = 40) {
  const at = await app.box(SHOWS);
  const height = await app.page.run(() => document.querySelector<HTMLElement>(".tscr canvas")!.getBoundingClientRect().height) ;
  const rows = app.shell.size!.rows;
  return { x: at.left + x, y: at.top + (n + 0.5) * (height / rows) };
}

test("the menu shows the terminal with the keyboard in it, keys go to the shell, and the same item hides it", async () => {
  await inApp({ files: { "notes.md": "hi" } }, async (app) => {
    await terminal(app);
    await runs(app, "ls; echo a$((40+2))b '~|@'", 2);
    expect(printed(app)).toContain("notes.md");
    expect(printed(app)).toContain("a42b ~|@");
    // Escape belongs to the program, and changes nothing in the app.
    await app.page.type("read -rsn1 k; printf '%d' \"'$k\"");
    await app.page.press("Enter");
    await wait(200);
    await app.page.press("Escape");
    await prompts(app, 3);
    expect(printed(app)).toContain("27");
    await app.box(SHOWS);
    app.shell.menu("terminal");
    await app.gone(SHOWS);
    await app.until("the message has the keyboard", (css) => document.activeElement?.matches(css) ?? false, FIELD);
    // It is the same shell when it comes back.
    app.shell.menu("terminal");
    await app.box(SHOWS);
    await wait(100);
    await runs(app, "echo $?-again", 4);
    expect(printed(app)).toContain("0-again");
  });
});

test("a command's output goes into the message, and Servo gets it as words that are not the owner's", async () => {
  await inApp({ replies: [{ text: "Seen." }, { text: "Both." }] }, async (app) => {
    await terminal(app);
    await runs(app, "printf 'one\\ntwo %s\\n' $((1+1))", 2);
    await runs(app, "true", 3);
    await app.page.move(await row(app, 1));
    await app.click('button[aria-label="Attach this output as context"]');
    await app.until("the message names it", (css) => document.querySelector<HTMLElement>(css)?.innerText.includes("terminal") ?? false, FIELD);
    await app.page.type("why?");
    await app.page.press("Enter");
    await app.says("Seen.");
    const asked = app.world.requests().at(-1)!;
    expect(asked).toContain("two 2");
    expect(asked).toContain("@terminal");
    // The message says it, and no block of its own does.
    expect((await app.talk()).match(/terminal/g)).toHaveLength(1);
    await app.click('[role="log"] .fm', "@terminal");
    await app.box("aside", "");
    await app.until("it shows what was printed", () => !!document.querySelector<HTMLElement>("aside")?.innerText.includes("two 2"));
  });
});

test("a script of the project runs in a terminal of its own, the browser comes up for its page, and the button stops it", async () => {
  const serve = `import http.server, sys
class Page(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.send_response(200); self.send_header("content-type", "text/html"); self.end_headers(); self.wfile.write(b"<p>hi")
it = http.server.HTTPServer(("127.0.0.1", 0), Page)
print(f"Local: http://localhost:{it.server_port}/", flush=True)
it.serve_forever()
`;
  const files = { "serve.py": serve, ".servo/scripts.json": JSON.stringify({ scripts: { serve: "python3 serve.py", breaks: "echo oh no; sh -c 'exit 7'" } }) };
  await inApp({ files, replies: [{ text: "Fixed." }] }, async (app) => {
    const row = '.lmenu.on [role="menuitem"]';
    app.shell.menu("run-script");
    await app.click(row, "breaks");
    await app.box(".lfoot", "breaks failed with exit code 7");
    await app.click(".lfoot button", "Ask to fix");
    await app.until("the message asks it", (css) => document.querySelector<HTMLElement>(css)?.innerText.includes("Find out why “breaks” fails, and fix it") ?? false, FIELD);
    await app.click('button[aria-label="Scripts"]');
    await app.click(row, "serve");
    // Its page opens by itself, in the browser that this window only has in name.
    await app.box('aside [placeholder="Type an address"]');
    await app.click('button[aria-label="Scripts"]');
    await app.box('button[aria-label="Open the page of serve"]');
    await app.click(row, "serve");
    await app.box(".lfoot", "serve is ready on localhost:");
    expect(await app.page.run((css) => document.querySelectorAll(css).length, TAB)).toBe(2);
    app.shell.menu("run-script");
    await app.gone(".lfoot");
    await app.box('button[aria-label="Run serve"]');
  });
});

test("the folder opens in another app, and then in the same one again", async () => {
  await inApp({ replies: [{ text: "Hi." }] }, async (app) => {
    await app.send("Hi");
    await app.says("Hi.");
    app.shell.menu("open-in");
    await app.click('.lmenu.on [role="menuitem"]', "Zed");
    app.shell.menu("open-in");
    const opened = `open_in /Applications/Zed.app ${app.world.project}`;
    await until("it opens twice", () => app.shell.asked.filter((it) => it === opened).length === 2);
  });
});

test("selected lines go into the message with a comment", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    await runs(app, "printf 'alpha\\nbeta\\ngamma\\n'", 2);
    await app.page.drag(await row(app, 2, 1), await row(app, 3, 60));
    await app.box(".selbar", "2 lines");
    await app.click(".selbar button", "Attach as context");
    await app.until("the message names it", (css) => document.querySelector<HTMLElement>(css)?.innerText.includes("terminal") ?? false, FIELD);
    await app.gone(".selbar");
    // A double click takes a word.
    await app.page.click(await row(app, 1, 10), 2);
    await app.box(".selbar", "1 line");
    const copied = await app.page.run(() => {
      const data = new DataTransfer();
      document.activeElement!.dispatchEvent(new ClipboardEvent("copy", { clipboardData: data, bubbles: true, cancelable: true }));
      return data.getData("text/plain");
    });
    expect(copied).toBe("alpha");
  });
});

test("a tab is named after what runs, and closing it then asks first", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    await app.box(TAB, "bash");
    await app.page.type("sleep 60");
    await app.page.press("Enter");
    await app.box(TAB, "sleep 60");
    await app.box('aside .segs [aria-label="Something runs in it"]');
    await app.click('button[aria-label="Close sleep 60"]');
    await app.box(".fkb", "sleep 60 is still running.");
    await app.click(".fkb button", "Keep");
    await app.gone(".fkb");
    app.shell.menu("quit");
    await app.box("dialog.quit h2", "A command in a terminal still runs");
    await app.click("dialog.quit button", "Cancel");
    await app.gone("dialog.quit");
    expect(app.shell.asked).not.toContain("quit");
    await app.click('button[aria-label="Close sleep 60"]');
    await app.click(".fkb button", "Stop and close");
    await app.gone(TAB);
    await app.box(".tpane .none", "No terminal open.");
    // With nothing that runs, nothing is asked.
    app.shell.menu("quit");
    await until("the app quits", () => app.shell.asked.includes("quit"));
  });
});

test("terminals can be renamed and reordered, go on out of sight, and leave with their shell", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    await app.click('button[aria-label="New terminal"]');
    await prompts(app, 2);
    await app.click(TAB, "bash", 2);
    await app.box(".renm");
    await app.page.press("Control", "a");
    await app.page.type("server");
    await app.page.press("Enter");
    const from = await app.box(TAB, "server");
    const names = () => app.page.run((css) => [...document.querySelectorAll<HTMLElement>(css)].map((it) => it.innerText.trim()), TAB);
    const before = await names();
    const to = before[0] === "server" ? { x: from.right + 110, y: from.y } : { x: from.left - 110, y: from.y };
    await app.page.drag(from, { x: (from.x + to.x) / 2, y: to.y }, to);
    expect(await names()).toEqual([...before].reverse());
    await wait(100);
    await app.page.type("sleep 0.4; echo b$((4*4))");
    await app.page.press("Enter");
    await app.click("aside .segs .sg", "Files");
    await until("it goes on", () => printed(app).includes("b16"));
    await app.click("aside .segs .sg", "Terminal");
    await wait(200);
    await app.page.type("exit");
    await app.page.press("Enter");
    await app.gone(TAB, "server");
    expect(await names()).toEqual(["bash"]);
  });
});

test("what a program prints opens and changes nothing by itself", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    const title = await app.page.run(() => document.title);
    await runs(app, "printf '\\033]0;taken\\007\\033]52;c;aGk=\\007see https://example.com/a now\\n'", 2);
    const link = await row(app, 1, 60);
    await app.page.click(link);
    expect(await app.page.run(() => document.title)).toBe(title);
    expect(app.shell.asked).toEqual([]);
  });
});

test("a shell that ends by itself leaves the keyboard in the message, and another session keeps its own terminals", async () => {
  await inApp({ replies: [{ text: "Hello." }] }, async (app) => {
    await terminal(app);
    await app.page.type("sleep 1; exit");
    await app.page.press("Enter");
    await app.click(FIELD);
    await app.page.type("still ");
    await app.gone(TAB);
    await app.page.type("here");
    expect((await app.field()).text.trim()).toBe("still here");
    // The terminals of a session go on while another one is in view.
    await app.page.press("Enter");
    await app.says("Hello.");
    await app.click('button[aria-label="New terminal"]');
    await prompts(app, 2);
    await app.page.type("sleep 0.5; echo c$((5*5))");
    await app.page.press("Enter");
    await app.click('button[aria-label="New"]');
    await until("it goes on", () => printed(app).includes("c25"));
  });
});

test("a zoomed window draws its letters as fine as the screen can, and selects what is under the pointer", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    await runs(app, "printf 'alpha\\nbeta\\n'", 2);
    const fine = () => app.page.run(() => {
      const it = document.querySelector<HTMLCanvasElement>(".tscr canvas")!;
      return it.width / it.getBoundingClientRect().width / window.devicePixelRatio;
    });
    expect(await fine()).toBeCloseTo(1, 1);
    app.shell.menu("zoom-in");
    app.shell.menu("zoom-in");
    const zoom = await app.until("it is zoomed", () => {
      const now = Number(document.querySelector<HTMLElement>(".sv")!.style.getPropertyValue("--zoom"));
      // The first step alone is 1.1.
      return now > 1.1 && now;
    });
    await wait(300);
    expect(await fine()).toBeCloseTo(zoom, 1);
    await app.page.click(await row(app, 2, 10), 2);
    await app.box(".selbar", "1 line");
    await app.click(".selbar button", "Attach as context");
    await app.until("the message names it", (css) => document.querySelector<HTMLElement>(css)?.innerText.includes("terminal") ?? false, FIELD);
    await app.page.press("Enter");
    await app.says("Done.");
    expect(app.world.requests().at(-1)).toContain("beta");
  });
});

test("what is lit reaches as far to the right as to the left, and nothing shows through the bar beside it", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    await runs(app, "printf 'alpha\\nbeta\\ngamma\\ndelta\\n'", 2);
    const gaps = (css: string) => app.page.run((css) => {
      const [paper, it] = [document.querySelector(".term")!, document.querySelector(css)!].map((one) => one.getBoundingClientRect());
      return { left: it!.left - paper!.left, right: paper!.right - it!.right };
    }, css);
    await app.page.move(await row(app, 2));
    await app.box(".tcover");
    const lit = await gaps(".tcover");
    expect(lit.right).toBeCloseTo(lit.left, 0);
    // The rows end with a whole letter, so up to one letter is left.
    const rows = await gaps(".tscr canvas");
    const letter = await app.page.run((columns) => document.querySelector(".tscr canvas")!.getBoundingClientRect().width / columns, app.shell.size!.columns);
    expect(rows.right).toBeGreaterThanOrEqual(rows.left - 1);
    expect(rows.right).toBeLessThan(rows.left + letter + 1);
    await app.page.drag(await row(app, 1, 1), await row(app, 2, 60));
    await app.box(".selbar", "2 lines");
    for (const isLight of [true, false]) {
      const ground = await app.page.run((isLight) => {
        const root = document.querySelector(".sv")!;
        const own = root.className;
        root.classList.toggle("light", isLight);
        const color = getComputedStyle(document.querySelector(".selbar")!).backgroundColor;
        root.className = own;
        return color;
      }, isLight);
      expect(ground, `light ${isLight}`).toMatch(/^rgb\(/);
    }
  });
});

test("in dark, a color is as strong as in another terminal, and black is darker than the page", async () => {
  await inApp({}, async (app) => {
    await terminal(app);
    await runs(app, "printf '\\033[44m%20s\\n\\033[42m%20s\\n\\033[40m%20s\\n\\033[0m'", 2);
    // The window follows the system, which is light here. Another zoom has the terminal look at the colors again.
    await app.page.run(() => document.querySelector(".sv")!.classList.remove("light"));
    app.shell.menu("zoom-in");
    const colors = () => app.page.run((rows) => {
      const it = document.querySelector<HTMLCanvasElement>(".tscr canvas")!;
      const copy = Object.assign(document.createElement("canvas"), { width: it.width, height: it.height }).getContext("2d")!;
      copy.drawImage(it, 0, 0);
      return [1, 2, 3].map((n) => [...copy.getImageData(30, Math.round(((n + 0.5) * it.height) / rows), 1, 1).data.slice(0, 3)]);
    }, app.shell.size!.rows);
    await wait(500);
    expect(await colors()).toEqual([[0x01, 0xa7, 0xff], [0x82, 0xcb, 0x4d], [0x0d, 0x0f, 0x12]]);
  });
});
