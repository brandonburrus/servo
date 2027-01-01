import { type ChildProcess, execFileSync, spawn } from "node:child_process";
import { webcrypto } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import type * as Servo from "servo-protocol";
import { afterAll, beforeAll, describe, expect, test } from "vitest";
import { nameOfBrowser, pickOf } from "../src/host/browser";
import { bytesOf, encoded } from "../src/host/key";
import { Shared } from "../src/host/tabs";
import { Browsers, type SignedIn } from "../src/model/browsers";
import { Folders } from "../src/model/folders";
import { browserGroups } from "../src/model/pages";
import { Problem, type Server } from "../src/model/server";
import { CHROMIUM, Chromium } from "./chromium";
import { SERVO, World, until } from "./world";

test("what a browser signs is what Servo compares", async () => {
  // The same numbers as in `plugins/web/src/signed.rs`.
  const asked = { servo: "0123456789abcdef", challenge: encoded(new Uint8Array(32).fill(7)) };
  const bytes = bytesOf(asked, "http://localhost:5470", { code: "7K3M-Q9TX-4HBC", key: new Uint8Array(65).fill(4) });
  expect(encoded(new Uint8Array(await webcrypto.subtle.digest("SHA-256", bytes)))).toBe("BQNcv6BCKbMzH0ibeNjiEkyLMzvzsCpDA1aDsUlKwos");
});

test("a browser is known by its name and its system", () => {
  const chrome = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
  expect(nameOfBrowser(chrome)).toBe("Chrome on Mac");
  expect(nameOfBrowser(`${chrome} Edg/143.0.0.0`)).toBe("Edge on Mac");
  expect(nameOfBrowser("Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0")).toBe("Firefox on Linux");
  expect(nameOfBrowser("something")).toBe("Browser");
});

test("the keys of the app's menus work where the browser leaves them", () => {
  const key = (name: string, more: object = {}) => ({ key: name, code: "", metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...more });
  expect(pickOf(key("k", { metaKey: true }), true)).toBe("search");
  expect(pickOf(key("k", { ctrlKey: true }), true)).toBeUndefined();
  expect(pickOf(key("k", { ctrlKey: true }), false)).toBe("search");
  expect(pickOf(key("k"), false)).toBeUndefined();
  expect(pickOf(key("∫", { code: "KeyB", metaKey: true, altKey: true }), true)).toBe("panel");
  expect(pickOf(key("G", { metaKey: true, shiftKey: true }), true)).toBe("find-previous");
  expect(pickOf(key("n", { metaKey: true }), true)).toBeUndefined();
});

test("two tabs keep what each of them changed", () => {
  const kept = new Map<string, string>();
  const storage = { getItem: (name: string) => kept.get(name) ?? null, setItem: (name: string, it: string) => void kept.set(name, it) };
  const [one, other] = [new Shared(storage), new Shared(storage)];
  const now = () => JSON.parse(kept.get("own")!) as object;
  storage.setItem("own", JSON.stringify({ roots: ["/a"], sessions: ["1", "2"] }));
  one.read("own");
  other.read("own");
  one.write("own", JSON.stringify({ roots: ["/a"], sessions: ["1", "2", "3"] }));
  other.write("own", JSON.stringify({ roots: ["/a", "/b"], sessions: ["2"] }));
  expect(now()).toEqual({ roots: ["/a", "/b"], sessions: ["2", "3"] });
  // The first one didn't hear of it yet, and what it writes next takes nothing back.
  one.write("own", JSON.stringify({ roots: ["/a"], sessions: ["1", "2", "3", "4"] }));
  expect(now()).toEqual({ roots: ["/a", "/b"], sessions: ["2", "3", "4"] });
  expect(JSON.parse(one.heard("own", JSON.stringify({ roots: ["/a"], sessions: ["1", "2", "3", "4"] })))).toEqual(now());
  one.write("own", JSON.stringify({ roots: ["/b"], sessions: ["4"] }));
  expect(now()).toEqual({ roots: ["/b"], sessions: ["4"] });
});

test("the settings list the browsers, and show a link only while it is asked for", async () => {
  const seen = { address: "http://localhost:5470", since: 0, seen: Date.now() / 1000 - 7200, is_here: false, is_own: false };
  const all: SignedIn = { password: true, browsers: [{ ...seen, id: "a", name: "Safari on Mac", is_here: true, is_own: true }, { ...seen, id: "b", name: "Firefox on Mac", by: "Safari on Mac" }] };
  let isThere = true;
  let canMake = false;
  const it = new Browsers({
    list: async () => {
      if (!isThere) throw Problem.gone();
      return all;
    },
    link: async () => "http://localhost:5470/#7K3M-Q9TX-4HBC",
    forget: async (id) => ({ ...all, browsers: all.browsers.filter((one) => one.id !== id) }),
    passkey: {
      add: async () => {
        if (!canMake) throw new Problem("No passkey was added");
        return { ...all, browsers: all.browsers.map((one) => ({ ...one, has_passkey: one.is_own })) };
      },
      drop: async () => all,
    },
  }, () => {});
  const rows = () => browserGroups(it).flatMap((group) => group.rows.map((row) => `${row.label}: ${row.help}`));
  expect(rows()).toEqual([]);
  await it.read();
  expect(rows().slice(0, 2)).toEqual(["Safari on Mac: localhost:5470, now", "Firefox on Mac: localhost:5470, 2h ago, let in by Safari on Mac"]);
  expect(browserGroups(it)[0]!.rows.map((row) => row.act?.name)).toEqual([undefined, "Forget"]);
  const passkey = () => browserGroups(it).find((group) => group.name === "Passkey")!.rows[0]!;
  await it.flipPasskey();
  expect([passkey().label, passkey().bad, passkey().act!.name]).toEqual(["No passkey in this browser", "No passkey was added", "Add"]);
  canMake = true;
  await it.flipPasskey();
  expect([passkey().label, passkey().bad, passkey().act!.name]).toEqual(["This browser has a passkey", undefined, "Remove"]);
  expect(rows()[0]).toBe("Safari on Mac: localhost:5470, now, with a passkey");
  await it.flipPasskey();
  expect(passkey().act!.name).toBe("Add");
  await it.asksLink();
  expect(rows().at(4)).toContain("http://localhost:5470/#7K3M-Q9TX-4HBC: Or open localhost:5470 there and type 7K3M-Q9TX-4HBC.");
  await it.asksLink();
  expect(rows()).toHaveLength(5);
  await it.forget("b");
  // While Servo is away, what was read stays.
  isThere = false;
  await it.read();
  expect(rows()).toHaveLength(4);
});

describe("a folder", () => {
  const all: Record<string, string[]> = { "/home/me": ["/home/me/code"], "/home/me/code": [], "/": ["/home"] };
  const folders = () => new Folders({
    ready: async () => ({ user_home: "/home/me" }),
    ask: async (_: string, { path }: { path: string }) => {
      if (!all[path]) throw new Problem(`there is no ${path}`);
      return { folders: all[path].map((it) => ({ path: it })) } as Servo.FolderList;
    },
  } as unknown as Server);
  const settled = (it: Folders) => until("it is read", () => !!it.path && !it.isReading);

  test("is found from the home folder on, and by its path", async () => {
    const it = folders();
    const chosen = it.ask();
    await settled(it);
    expect([it.path, it.trail.map((one) => one.name)]).toEqual(["/home/me", ["me"]]);
    await it.go(" ~/code/ ");
    expect([it.path, it.trail.map((one) => one.name)]).toEqual(["/home/me/code", ["me", "code"]]);
    await it.go("/");
    expect(it.trail).toEqual([{ name: "/", path: "/" }]);
    await it.go("~/code");
    it.choose();
    expect([await chosen, it.act]).toEqual(["/home/me/code", null]);
  });

  test("that isn't there leaves what was shown, and nothing is chosen by closing", async () => {
    const it = folders();
    const chosen = it.ask("Save");
    await settled(it);
    await it.go("/gone");
    expect([it.path, it.problem?.message, it.act]).toEqual(["/home/me", "There is no /gone", "Save"]);
    it.close();
    expect(await chosen).toBeNull();
  });
});

/** `servo web` with the page that is packed into it, in a real browser. */
describe.skipIf(!CHROMIUM || !SERVO)("the page of `servo web`", () => {
  let chromium: Chromium;
  beforeAll(async () => {
    chromium = new Chromium(CHROMIUM!);
    await chromium.starts();
  }, 60_000);
  afterAll(() => chromium.end());

  /** One that runs until it is ended, and what it said so far. */
  async function serves(world: World, port = "0") {
    const child: ChildProcess = spawn(SERVO!, ["web", "--port", port], { env: world.env, cwd: world.home });
    const own = { said: "", link: "", address: "", end: async () => {} };
    for (const from of [child.stdout!, child.stderr!]) from.on("data", (it) => (own.said += it));
    const gone = new Promise<void>((done) => child.on("close", () => done()));
    own.end = async () => {
      child.kill("SIGINT");
      await gone;
    };
    await until("it serves", () => own.said.includes("Ctrl+C ends it") || child.exitCode !== null);
    own.link = /Sign in:\s+(\S+)/.exec(own.said)?.[1] ?? "";
    own.address = own.link.split("/#")[0]!;
    expect(own.address, own.said).toMatch(/^http:\/\/localhost:\d+$/);
    return own;
  }

  async function tab() {
    const wire = await chromium.tab();
    let last = 0;
    const waiting = new Map<number, (it: { result?: { result?: { value?: unknown } } }) => void>();
    wire.hear((message) => {
      const { id, ...it } = JSON.parse(message);
      waiting.get(id)?.(it);
      waiting.delete(id);
    });
    const ask = (method: string, params: object) =>
      new Promise<{ result?: { result?: { value?: unknown } } }>((done) => {
        waiting.set(++last, done);
        wire.send(JSON.stringify({ id: last, method, params }));
      });
    const run = async (expression: string) =>
      (await ask("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true, userGesture: true })).result?.result?.value;
    const shows = async (what: string) => {
      const giveUp = Date.now() + 15_000;
      while (!String(await run("document.body?.innerText ?? ''").catch(() => "")).includes(what)) {
        if (Date.now() > giveUp) throw new Error(`never showed ${what}, but: ${await run("document.body.innerText")}`);
        await new Promise((done) => setTimeout(done, 30));
      }
    };
    const type = (text: string) => ask("Input.insertText", { text });
    const enter = async () => {
      for (const kind of ["keyDown", "keyUp"])
        await ask("Input.dispatchKeyEvent", { type: kind, key: "Enter", code: "Enter", windowsVirtualKeyCode: 13, ...(kind === "keyDown" ? { text: "\r" } : {}) });
    };
    /** Press the button with this name, once it is there. */
    const press = async (name: string) => {
      const it = `[...document.querySelectorAll("button:enabled")].find((it) => it.innerText.trim() === ${JSON.stringify(name)})`;
      const giveUp = Date.now() + 15_000;
      while (!(await run(`(() => { const it = ${it}; it?.click(); return !!it; })()`))) {
        if (Date.now() > giveUp) throw new Error(`there never was a button ${name}, but: ${await run("document.body.innerText")}`);
        await new Promise((done) => setTimeout(done, 30));
      }
    };
    /** Wait until this is true in the page. */
    const becomes = async (what: string, is: string) => {
      const giveUp = Date.now() + 15_000;
      while (!(await run(is))) {
        if (Date.now() > giveUp) throw new Error(`never: ${what}, but: ${await run("document.body.innerText")}`);
        await new Promise((done) => setTimeout(done, 30));
      }
    };
    /** Drag from the middle of one element to that of another. */
    const drag = async (from: string, to: string) => {
      const spot = (it: string) => run(`(() => { const { left, top, width, height } = (${it}).getBoundingClientRect(); return { x: left + width / 2, y: top + height / 2 }; })()`) as Promise<{ x: number; y: number }>;
      // The lines are drawn anew once their colors are known.
      await becomes("both ends are there", `!!(${from}) && !!(${to})`);
      const [a, b] = [await spot(from), await spot(to)];
      for (const [type, at] of [["mousePressed", a], ["mouseMoved", { x: a.x + 8, y: a.y }], ["mouseMoved", b], ["mouseReleased", b]] as const)
        await ask("Input.dispatchMouseEvent", { type, ...at, button: "left", buttons: type === "mouseReleased" ? 0 : 1, clickCount: 1 });
    };
    return { ask, run, becomes, shows, type, enter, press, drag, go: (url: string) => ask("Page.navigate", { url }) };
  }

  test("lets a browser in once, works in a session, and goes on after a restart", () =>
    World.with([{ text: "Hello there." }, { text: "Still here." }], "all", async (world) => {
      let web = await serves(world);
      try {
        const own = await tab();
        await own.go(web.address);
        await own.shows("Sign in to Servo");
        await own.run(`document.querySelector("input").focus()`);
        await own.type("0000-0000-0000");
        await own.enter();
        await own.shows("This code doesn’t work.");

        await own.go("about:blank");
        await own.go(web.link);
        await own.shows("Where is your code?");
        // Neither the address nor the history has the code.
        expect(await own.run("location.href")).toBe(`${web.address}/`);
        expect(web.said).toMatch(/✓ Chrome on \w+ signed in\./);

        await own.press("Choose a folder…");
        await own.press("work");
        await own.press("Open work");
        // The first start asks about GitHub last.
        await own.press("Not now\nIt stays in the settings");
        await own.shows("New session in work");
        await own.run(`document.querySelector(".mdin").focus()`);
        await own.type("Say hello");
        await own.enter();
        await own.shows("Hello there.");
        const path = String(await own.run("location.pathname"));
        expect(path).toMatch(/^\/s\/[0-9A-Z]{26}$/);
        // Its own address shows it again, without a link.
        await own.go("about:blank");
        await own.go(web.address + path);
        await own.shows("Hello there.");
        await own.shows("The title");
        const other = await tab();
        await other.go(web.address + path);
        await other.shows("Hello there.");

        const port = web.address.split(":")[2]!;
        await web.end();
        await own.run(`document.querySelector(".mdin").focus()`);
        await own.type("And now?");
        await own.enter();
        web = await serves(world, port);
        await own.shows("Still here.");

      } finally {
        await web.end();
      }
    }), 60_000);

  /** An element of the page with just this text. */
  const named = (text: string, inside = "") => `[...document.querySelectorAll(${JSON.stringify(`${inside} *`)})].find((it) => !it.children.length && it.textContent.trim() === ${JSON.stringify(text)})`;

  test("shows changes, agents, and jobs beside the conversation, and an agent has its own address", () =>
    World.with([
      { run: ["sed -i.old 's/two/TWO/' a.txt && rm a.txt.old", "agent start --name Look 'Look around'", "job start --name Server -- sh -c 'echo up; sleep 60'"] }, { text: "Started." },
      // Slow enough that the turn which started it is over, so that its end begins another one.
      { to: "Look around", text: "Looked.", pause: 2 }, { to: "Look around", run: ["sleep 60"] }, { text: "I see." }, { text: "Because." },
    ], "all", async (world) => {
      const git = (...args: string[]) => execFileSync("git", ["-c", "user.name=a", "-c", "user.email=a@b.c", ...args], { cwd: world.project, env: world.env });
      git("init", "-q");
      writeFileSync(join(world.project, "a.txt"), "one\ntwo\nthree\n");
      git("add", ".");
      git("commit", "-qm", "one");
      const web = await serves(world);
      try {
        const own = await tab();
        const tells = async (text: string) => {
          await own.run(`document.querySelector(".mdin").focus()`);
          await own.type(text);
          await own.enter();
        };
        await own.go(web.link);
        await own.press("Choose a folder…");
        await own.becomes("the folder is there", `!!${named("work", "dialog")}`);
        await own.run(`${named("work", "dialog")}.closest("button").click()`);
        await own.press("Open work");
        await own.press("Trust this folder");
        await own.press("Not now\nIt stays in the settings");
        await own.shows("New session in work");
        await tells("Begin");
        // The agent ends, which Servo is told.
        await own.shows("I see.");

        // The changes, and a comment on one of their lines.
        await own.run(`document.querySelector('[aria-label="Show the side panel"]').click()`);
        await own.becomes("the changes are there", `(() => { const it = ${named("Changes", "aside")}; it?.closest("button").click(); return !!${named("TWO", "aside")}; })()`);
        await own.drag(named("one", "aside .codec"), named("TWO", "aside .codec"));
        await own.becomes("lines are picked", `!!document.querySelector(".selbar")`);
        await own.run(`document.querySelector('.selbar [aria-label="Comment"]').click()`);
        await own.type("Why so loud?");
        await own.enter();
        await own.becomes("the comment is attached", `!document.querySelector(".selbar")`);
        await tells("See there");
        await own.shows("Because.");
        expect(world.requests().at(-1)).toContain("Why so loud?");
        expect(await own.run("location.pathname")).toMatch(/^\/s\/[0-9A-Z]{26}$/);

        // The agent, whose address leads back to it, and which hears what it is told and stops.
        await own.run(`${named("Agents", "aside")}.closest("button").click()`);
        await own.becomes("the agent is there", `!!${named("Look", "aside")}`);
        await own.run(`${named("Look", "aside")}.closest("button").click()`);
        await own.shows("Looked.");
        const path = String(await own.run("location.pathname"));
        expect(path).toMatch(/^\/s\/[0-9A-Z]{26}\/1$/);
        await own.go("about:blank");
        await own.go(web.address + path);
        await own.shows("Looked.");
        await tells("Go on");
        await own.becomes("it works", `!!document.querySelector('[aria-label="Stop this agent"]')`);
        await own.run(`document.querySelector('[aria-label="Stop this agent"]').click()`);
        await own.becomes("it stops", `!document.querySelector('[aria-label="Stop this agent"]')`);
        expect(await own.run("location.pathname")).toBe(path);

        // The background jobs of the session, where one is stopped.
        // An agent that isn't there leaves the session, and its address.
        await own.go(web.address + path.replace(/1$/, "9"));
        await own.becomes("the address is that of the session", `location.pathname === ${JSON.stringify(path.replace(/\/1$/, ""))}`);
        await own.shows("Because.");
        await tells("/jobs");
        await own.shows("sh -c");
        await own.run(`document.querySelector('[aria-label="Stop Server"]').click()`);
        await own.becomes("the job is stopped", `!document.querySelector('[aria-label="Stop Server"]')`);
      } finally {
        await web.end();
      }
    }), 60_000);

  test("shows automations, and starts a workflow", () =>
    World.with([{ text: "Hello Ada." }, { text: "She was greeted." }], "all", async (world) => {
      const put = (path: string, text: string) => {
        mkdirSync(join(world.home, ".servo", path, ".."), { recursive: true });
        writeFileSync(join(world.home, ".servo", path), text);
      };
      put("automations/tidy.md", `---\ndescription: Tidy the folder\ncwd: ${world.project}\non:\n  - every: 1d\nlimits: { tokens: 1000, day_tokens: 1000 }\n---\nTidy it.\n`);
      put("workflows/greet/WORKFLOW.md", "---\nname: greet\ndescription: Say hello to somebody\ninputs:\n  who (text): Whom to greet\n---\n\n# Greet\n\nSay hello to {{who}}.\n");
      const web = await serves(world);
      try {
        const own = await tab();
        await own.go(web.link);
        await own.press("Choose a folder…");
        await own.becomes("the folder is there", `!!${named("work", "dialog")}`);
        await own.run(`${named("work", "dialog")}.closest("button").click()`);
        await own.press("Open work");
        await own.press("Not now\nIt stays in the settings");
        await own.shows("New session in work");
        await own.run(`${named("Automations")}.closest("button").click()`);
        await own.becomes("the automation is listed", `!!document.querySelector('[aria-label="Open Tidy the folder"]')`);
        await own.run(`document.querySelector('[aria-label="Open Tidy the folder"]').click()`);
        await own.shows("It has not run yet.");

        await own.run(`${named("Workflows")}.closest("button").click()`);
        await own.press("Start…");
        await own.becomes("it asks whom", `!!document.querySelector("dialog input")`);
        await own.run(`document.querySelector("dialog input").focus()`);
        await own.type("Ada");
        await own.press("Start");
        await own.shows("Greet workflow finished");
        expect(world.requests().some((it) => it.includes("Say hello to Ada."))).toBe(true);
        expect(await own.run("location.pathname")).toMatch(/^\/s\/[0-9A-Z]{26}$/);
      } finally {
        await web.end();
      }
    }), 60_000);

  test("asks for a passkey after a while away, and goes on without one that is gone", () =>
    World.with([], "all", async (world) => {
      let web = await serves(world);
      const kept = join(world.home, ".servo/web/browsers.json");
      const away = async () => {
        await web.end();
        const all = JSON.parse(readFileSync(kept, "utf8")) as { browsers: { seen: number }[] };
        for (const it of all.browsers) it.seen -= 13 * 60 * 60;
        writeFileSync(kept, JSON.stringify(all));
        web = await serves(world, web.address.split(":")[2]);
      };
      try {
        const own = await tab();
        const keeper = async (isThere: boolean) => {
          await own.ask("WebAuthn.disable", {});
          await own.ask("WebAuthn.enable", {});
          await own.ask("WebAuthn.addVirtualAuthenticator", {
            options: { protocol: "ctap2", transport: "internal", hasResidentKey: true, hasUserVerification: true, isUserVerified: isThere, automaticPresenceSimulation: true },
          });
        };
        await keeper(true);
        await own.go(web.link);
        await own.shows("When you come back after 12 hours away");
        await own.press("Add a passkey");
        await own.shows("Where is your code?");
        expect(JSON.parse(says(world, ["status", "--json"])).browsers[0].passkey).toBe(true);
        // It is not asked for while the browser comes and goes.
        await own.go("about:blank");
        await own.go(web.address);
        await own.shows("Where is your code?");
        await own.go("about:blank");
        await away();
        await own.go(web.address);
        await own.shows("Use your passkey to go on.");
        await own.press("Use passkey");
        await own.shows("Where is your code?");

        // The settings let go of it, and make another.
        await own.go(`${web.address}/?settings=browsers`);
        await own.shows("This browser has a passkey");
        await own.press("Remove");
        await own.shows("No passkey in this browser");
        await own.press("Add");
        await own.shows("This browser has a passkey");

        // It is gone from the computer.
        await own.go("about:blank");
        await away();
        await keeper(true);
        await own.go(web.address);
        await own.press("Use passkey");
        await own.shows("The passkey wasn’t used.");
        await own.press("My passkey is gone");
        const gives = async (code: string) => {
          await own.run(`document.querySelector("input").select()`);
          await own.type(code);
          await own.enter();
        };
        await own.shows("Go on without the passkey");
        await gives("0000-0000-0000");
        await own.shows("This code doesn’t work.");
        // The passkey stands until a right one, so there is nothing to offer.
        expect(await own.run(`localStorage.getItem("servo.passkey")`)).toBe("1");
        await gives(web.link.split("#")[1]!);
        // It is offered another.
        await own.shows("When you come back after 12 hours away");
        await own.press("Not now");
        await own.shows("Where is your code?");
        const { browsers } = JSON.parse(says(world, ["status", "--json"])) as { browsers: { passkey: boolean }[] };
        expect(browsers.map((it) => it.passkey)).toEqual([false]);

        // The password can stand in for a passkey, too.
        await own.go(`${web.address}/?settings=browsers`);
        await own.press("Add");
        await own.shows("This browser has a passkey");
        says(world, ["password"], "correct horse\n");
        const types = async (text: string) => {
          await own.run(`document.querySelector("input[type=password]").focus()`);
          await own.type(text);
          await own.enter();
        };
        await own.shows("This Servo asks for a password now.");
        await types("correct horse");
        await own.shows("This browser has a passkey");
        await own.go("about:blank");
        await away();
        await own.go(web.address);
        await own.press("Use the password");
        await types("wrong");
        await own.shows("That isn’t the password. 4 more tries");
        await types("correct horse");
        await own.shows("Where is your code?");
      } finally {
        await web.end();
      }
    }), 60_000);

  const says = (world: World, args: string[], input = "") => execFileSync(SERVO!, ["web", ...args], { env: world.env, input, encoding: "utf8" });

  test("asks for the password after the link, and signs a browser out that guesses", () =>
    World.with([], "all", async (world) => {
      expect(says(world, ["password"], "correct horse\n")).toContain("✓ The access password is set.");
      const web = await serves(world);
      try {
        const own = await tab();
        const gives = async (text: string) => {
          await own.run(`document.querySelector("input[type=password]").focus()`);
          await own.type(text);
          await own.enter();
        };
        await own.go(web.link);
        await own.shows("The link was right. This Servo also has a password.");
        await gives("wrong one");
        await own.shows("That isn’t the password. 4 more tries");
        expect(web.said).not.toContain("signed in.");
        // The link is used up, and what counts is that the browser is known.
        await own.go("about:blank");
        await own.go(web.address);
        await own.shows("This Servo asks for a password now.");
        await gives("correct horse");
        await own.shows("Where is your code?");
        await until("the terminal says so", () => web.said.includes("signed in."));

        // Another password is asked for at once, and the page that was open is gone.
        expect(says(world, ["password"], "another horse\n")).toContain("The signed-in browser is asked for it now.");
        await own.shows("Access password");
        for (const more of ["4 more tries", "3 more tries", "2 more tries", "One more try"]) {
          await gives("correct horse");
          await own.shows(more);
        }
        await gives("correct horse");
        await own.shows("This browser was signed out");
        await own.press("I have a code");
        await own.shows("Sign in to Servo");
        expect(JSON.parse(says(world, ["status", "--json"]))).toMatchObject({ address: web.address, password: true, browsers: [] });
      } finally {
        await web.end();
      }
    }), 60_000);

  test("lets another browser in from the settings, and signs it out", () =>
    World.with([], "all", async (world) => {
      const web = await serves(world);
      try {
        const own = await tab();
        await own.go(web.link);
        await own.shows("Where is your code?");
        // They open over the page, which goes on under them, and Back closes them.
        const layer = "document.querySelector('dialog[aria-label=Settings]')";
        const settings = `(() => {
          const mac = navigator.userAgent.includes("Mac");
          dispatchEvent(new KeyboardEvent("keydown", { key: ",", code: "Comma", metaKey: mac, ctrlKey: !mac }));
        })()`;
        await own.run("window.stays = true");
        await own.run(settings);
        await own.shows("When Servo opens");
        expect(await own.run("location.search")).toBe("?settings=");
        // What only the app has is not offered.
        for (const only of ["Keep in the menu bar", "Quick window"])
          expect(await own.run(`${layer}.innerText.includes("${only}")`)).toBe(false);
        await own.run("history.back()");
        await own.becomes("the settings are closed", `!${layer}`);
        await own.run(settings);
        await own.press("Browsers");
        await own.shows("This browser");
        await own.run(`${layer}.querySelector('[aria-label=Close]').click()`);
        await own.becomes("the settings are closed again", `!${layer} && !location.search`);
        expect(await own.run("window.stays")).toBe(true);
        await own.go(`${web.address}/?settings=browsers`);
        await own.shows("This browser");
        await own.press("Show link");
        await own.shows("Only one browser can use it.");
        const link = String(await own.run("document.body.innerText.match(/http:\\S+#[0-9A-Z-]+/)[0]"));
        // Chromium has one set of keys for all of its tabs, so another address stands for another browser.
        expect(link).toMatch(new RegExp(`^${web.address}/#[0-9A-Z-]{14}$`));
        expect(says(world, ["status"])).toMatch(/Chrome on \w+ .*open now/);
        expect(says(world, ["forget", "--all"])).toContain("✓ Signed out 1 browser.");
        await own.shows("Sign in to Servo");
      } finally {
        await web.end();
      }
    }), 60_000);
});
