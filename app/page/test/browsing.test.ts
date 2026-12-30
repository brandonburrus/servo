import type * as Servo from "servo-protocol";
import { type Server as Http, createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { Browser } from "../src/model/browser/browser";
import type { Wire } from "../src/model/browser/cdp";
import { Sites, addressOf, names } from "../src/model/browser/sites";
import { type Chromium as Views_, type Told, Views } from "../src/model/browser/views";
import { type Server } from "../src/model/server";
import { CHROMIUM, Chromium } from "./chromium";

describe("sites", () => {
  it.each([
    ["example.com", "https://example.com/a", true], ["example.com", "http://example.com/", true], ["example.com", "https://example.com:8443/", false],
    ["example.com", "https://an.example.com/", false], ["*.example.com", "https://an.example.com/", true], ["*.example.com", "https://example.com/", false],
    ["*.example.com", "https://notexample.com/", false], ["localhost:3000", "http://localhost:3000/x", true], ["localhost:3000", "http://localhost:3001/", false],
    ["example.com", "file:///example.com", false], ["", "https://example.com/", false],
  ])("%s names %s: %s", (rule, address, is) => expect(names(rule, address)).toBe(is));

  it("denies every port, and before anything that allows", () => {
    const sites = new Sites();
    sites.knows({ permissions: { sites: { session: ["bad.example:8443", "good.example"], config: [{ site: "bad.example", is_allowed: false }] } } } as Servo.State);
    expect(sites.isAllowed("https://bad.example:8443/")).toBe(false);
    expect(sites.isAllowed("https://good.example/")).toBe(true);
  });

  it("knows the session's own servers by their port on this computer", () => {
    const sites = new Sites();
    sites.knows({ ports: [{ port: 5173, job: "web", pid: 7 }, { port: 5470, job: "x", pid: 8 }] });
    expect(sites.own("http://127.0.0.1:5173/a")).toBe("localhost:5173");
    expect(sites.own("http://localhost:5174/")).toBeNull();
    expect(sites.own("http://localhost.evil.example:5173/")).toBeNull();
    expect(sites.own("http://localhost:5470/")).toBeNull();
  });

  it.each([
    ["localhost:5173", "http://localhost:5173/"], ["example.com/a b", null], ["example.com/a", "https://example.com/a"], ["example.com:8080", "https://example.com:8080/"],
    ["http://example.com", "http://example.com/"], ["127.0.0.1:80/x", "http://127.0.0.1/x"], ["file:///etc/passwd", null], ["javascript:alert(1)", null],
    ["how to cook", null], ["word", null], ["data:text/html,x", null], [" ", null],
  ])("reads %j as %s", (typed, address) => expect(addressOf(typed)).toBe(address));
});

/** The app's views, played by tabs of an ordinary Chromium. */
class Played implements Views_ {
  heard: (told: Told) => void = () => {};
  opened: { tab: string; profile: string }[] = [];
  closed: string[] = [];
  private wires = new Map<string, Wire>();
  constructor(private readonly chromium: Chromium) {}
  async start(_: object, heard: (told: Told) => void) {
    this.heard = heard;
  }
  async open({ tab, profile }: { tab: string; profile: string }) {
    const wire = await this.chromium.tab();
    this.wires.set(tab, wire);
    this.opened.push({ tab, profile });
    wire.hear((message) => this.heard({ said: { tab, message } }));
    this.heard({ opened: { tab } });
  }
  send(tab: string, messages: string[]) {
    for (const it of messages) this.wires.get(tab)!.send(it);
  }
  place() {}
  close(tab: string) {
    this.closed.push(tab);
  }
}

describe.skipIf(!CHROMIUM)("the browser of a session", () => {
  let chromium: Chromium;
  let servers: Http[];
  let ports: number[];
  let played: Played;
  let browser: Browser;
  let asked: Servo.AskForBrowser[];
  let admitted: Servo.AdmitBrowser[];
  let decision: Servo.BrowserAllowed;
  let kept: Servo.BrowserTabs;
  let begins: () => Browser;
  const shows = vi.fn();
  let last = 0;

  beforeAll(async () => {
    chromium = new Chromium(CHROMIUM!);
    await chromium.starts();
    servers = [0, 1].map((at) => createServer((_, response) => {
      response.writeHead(200, { "content-type": "text/html" });
      response.end(`<title>Server ${at}</title><h1>Server ${at}</h1><a href="http://localhost:${ports[1 - at]}/next">Over</a><button>Press</button><input type=file><input aria-label=Note>`);
    }));
    await Promise.all(servers.map((it) => new Promise<void>((done) => it.listen(0, "127.0.0.1", done))));
    ports = servers.map((it) => (it.address() as AddressInfo).port);
  });
  afterAll(async () => {
    await chromium?.end();
    servers?.forEach((it) => it.close());
  });
  beforeEach(() => {
    played = new Played(chromium);
    asked = [];
    admitted = [];
    decision = { decision: "deny", reason: "the user did not allow it" };
    shows.mockReset();
    const server = {
      ask: async (method: string, it: Servo.AdmitBrowser & Servo.KeepBrowserTabs) => {
        if (method === "browser.tabs") return kept;
        if (method === "browser.keep") return void (kept = it.kept);
        admitted.push(it);
        return { address: "127.0.0.1:9", password: "p", profile: it.server ? `session-${it.server}` : "project" };
      },
      askIn: async (_: string, __: string, it: Servo.AskForBrowser) => (asked.push(it), decision),
    } as unknown as Server;
    kept = { names: 0, opened: 0 };
    begins = () => {
      const it = new Browser({ session: "s", root: "/work", handle: "h", draft: "", marked: () => {}, shows }, new Views(played, () => server), () => server);
      it.knows({ ports: [{ port: ports[0]!, job: "web", pid: 7 }] });
      return it;
    };
    browser = begins();
  });
  afterEach(() => browser.end());

  const run = (...args: string[]) => browser.run({ run: (last += 1), args, cwd: "/work" });
  const own = () => `localhost:${ports[0]}`;
  const other = () => `localhost:${ports[1]}`;
  const refOf = async (text: string) => new RegExp(`"${text}" (e\\d+)`).exec((await run("read")).stdout)![1]!;
  const until = (is: () => boolean) => vi.waitFor(() => expect(is()).toBe(true), 5000);

  it("opens a server of the session without asking, in a profile of its own", async () => {
    const done = await run("open", own());
    expect(done).toMatchObject({ exit: 0, stderr: "" });
    expect(done.stdout).toContain("Server 0");
    expect(asked).toEqual([]);
    expect(admitted).toEqual([expect.objectContaining({ server: own(), session: "s", allow: [], ports: [{ port: ports[0], pid: 7 }] })]);
    expect(played.opened[0]!.profile).toBe(`session-${own()}`);
    expect(browser.shown?.name).toBe("Server 0");
    expect(shows).toHaveBeenCalledWith(false);
  });

  it("asks for any other site, and leaves no empty tab when that is refused", async () => {
    const refused = await run("open", other());
    expect(refused).toMatchObject({ exit: 1, stdout: "", stderr: "error: the user did not allow it\n" });
    expect(asked).toEqual([{ run: last, wants: { type: "site", site: other(), address: `http://${other()}/` } }]);
    expect(browser.leaves).toEqual([]);
    decision = { decision: "once" };
    expect((await run("open", other())).stdout).toContain("Server 1");
    expect(admitted.at(-1)).toMatchObject({ project: "/work", allow: [other()] });
  });

  it("moves to another view when a link leads to pages that are kept apart", async () => {
    await run("open", own());
    decision = { decision: "session" };
    const done = await run("click", await refOf("Over"));
    expect(done.stdout).toContain(`Now at http://${other()}/next`);
    expect(done.stdout).toContain("Server 1");
    expect(played.opened.map((it) => it.profile)).toEqual([`session-${own()}`, "project"]);
    expect(played.closed).toEqual(["v1"]);
    expect((await run("read")).stdout).toContain("Server 1");
  });

  it("stays where it is when the owner says no to that", async () => {
    await run("open", own());
    const done = await run("click", await refOf("Over"));
    expect(done.stdout).toContain("the user did not allow it");
    expect(browser.shown?.address).toBe(`http://${own()}/`);
    expect(played.opened).toHaveLength(1);
  });

  it("gives a picture with what it says of it", async () => {
    await run("open", own());
    browser.covers = async ({ covers }) => `covered ${covers.length}`;
    expect(await run("picture")).toMatchObject({ exit: 0, stderr: "", picture: "covered 0", stdout: expect.stringContaining("what the tab shows") });
    expect(await run("picture", "e1", "--full")).toMatchObject({ exit: 2, stdout: "" });
  });

  const HERE = { x: 0, y: 0, width: 800, height: 600, is_shown: true };
  const MINUTE = 60_000;

  it("has its tabs again after a restart, and loads one when it is used or seen", async () => {
    await run("open", own());
    const old = await refOf("Press");
    browser.plus();
    await browser.goes(own());
    const last = browser.shown!;
    await until(() => kept.tabs?.length === 2);
    expect(kept.tabs).toEqual([
      { id: "t1", address: `http://${own()}/`, title: "Server 0", is_shared: true, is_driven: true, is_shown: false },
      { id: last.id, address: `http://${own()}/`, title: "Server 0", is_shared: false, is_driven: false, is_shown: true },
    ]);
    const before = kept;
    browser.end();
    kept = before;
    played.opened = [];

    browser = begins();
    await browser.recalls();
    expect(browser.leaves.map((it) => [it.id, it.name, it.tab])).toEqual([["t1", "Server 0", null], [last.id, "Server 0", null]]);
    expect(played.opened).toEqual([]);
    expect(browser.isUsed).toBe(false);
    // What the model remembers from before is nothing now, and no other thing has that name.
    expect((await run("click", old)).stderr).toContain("not on the page any more");
    expect(await refOf("Press")).not.toBe(old);
    expect(played.opened).toHaveLength(1);
    await browser.stirs(browser.shown!);
    expect(browser.shown!.address).toBe(`http://${own()}/`);
    expect(played.opened).toHaveLength(2);
  });

  it("lets a page rest that nobody uses, but not one that is seen or was filled in", async () => {
    await run("open", own());
    const leaf = browser.shown!;
    const { tab } = leaf;
    await browser.rests(Date.now() + 4 * MINUTE);
    expect(tab!.isFrozen).toBe(false);
    await browser.rests(Date.now() + 6 * MINUTE);
    expect(tab!.isFrozen).toBe(true);
    expect((await run("read")).stdout).toContain("Server 0");
    expect(tab!.isFrozen).toBe(false);
    browser.place(leaf, HERE);
    await browser.rests(Date.now() + 40 * MINUTE);
    expect(leaf.tab).toBe(tab);
    browser.place(leaf, { ...HERE, is_shown: false });

    expect((await run("type", await refOf("Note"), "a")).stderr).toBe("");
    await browser.rests(Date.now() + 40 * MINUTE);
    expect(leaf.tab).toBe(tab);
    await run("reload");
    await browser.rests(Date.now() + 40 * MINUTE);
    expect(leaf).toMatchObject({ tab: null, isAsleep: true, name: "Server 0", address: `http://${own()}/` });
    expect(played.closed).toHaveLength(1);
    expect((await run("read")).stdout).toContain("Server 0");
    expect(leaf.isAsleep).toBe(false);
  });

  it("answers a wrong line and one that has no page", async () => {
    expect(await run("clack")).toMatchObject({ exit: 2 });
    expect((await run("read")).stderr).toContain("browser open <address>");
    expect((await run("open", "file:///etc/passwd")).stderr).toContain("only web pages");
  });

  it("waits while the owner has it, and goes on when a message gives it back", async () => {
    await run("open", own());
    const tab = browser.shown!;
    played.heard({ touched: { tab: tab.view! } });
    expect(tab.tab!.holder).toBe("owner");
    expect((await run("read")).stderr).toContain("the owner has the browser");
    browser.giveAllBack();
    expect((await run("read")).exit).toBe(0);
  });

  it("hands over, and is told when it gets it back", async () => {
    await run("open", own());
    const asks = run("hand-over", "Sign in");
    await until(() => browser.shown?.wish === "Sign in");
    expect(shows).toHaveBeenCalledWith(true);
    browser.refuse(browser.shown!);
    expect(await asks).toMatchObject({ exit: 1, stderr: "error: the owner said no.\n" });

    const again = run("hand-over", "Sign in");
    await until(() => browser.shown?.wish === "Sign in");
    browser.take(browser.shown!);
    await until(() => browser.shown?.wish === null);
    browser.giveBack(browser.shown!);
    expect((await again).stdout).toContain("gave it back");

    const stopped = run("hand-over", "Sign in");
    await until(() => browser.shown?.wish === "Sign in");
    browser.cancel(last);
    expect((await stopped).stderr).toContain("stopped");
  });

  it("keeps a tab of the owner's from the model until it is shared", async () => {
    await run("open", own());
    const mine = browser.plus()!;
    await browser.goes(other(), mine);
    await until(() => mine.address === `http://${other()}/`);
    expect(asked).toEqual([]);
    expect((await run("tabs")).stdout).not.toContain(other());
    expect((await run("read")).stdout).toContain("Server 0");
    // Another page of the model's does not take the place of what the owner reads.
    await run("open", own(), "--new");
    expect(browser.shown).toBe(mine);
    browser.share(mine);
    expect((await run("read")).stderr).toContain("did not allow it");
    decision = { decision: "session" };
    expect((await run("read")).stdout).toContain("Server 1");
  });

  it("gives a page only the files that Servo checked", async () => {
    await run("open", own());
    decision = { decision: "once", files: ["/really/there.txt"] };
    const field = /button "Choose File[^"]*" (e\d+)/i.exec((await run("read")).stdout)?.[1] ?? /(e\d+)(?!.*e\d)/s.exec((await run("read")).stdout)![1]!;
    const sent = vi.spyOn(played, "send");
    await run("upload", field, "a.txt");
    expect(asked[0]?.wants).toMatchObject({ type: "upload", files: ["/work/a.txt"] });
    expect(sent.mock.calls.flatMap(([, it]) => it).find((it) => it.includes("setFileInputFiles"))).toContain("/really/there.txt");
  });

  it("lets a page load from a site that it was kept from", async () => {
    await run("open", own());
    browser.wasRefused({ profile: `session-${own()}`, site: "fonts.example:443", why: "not_allowed" });
    browser.wasRefused({ profile: "project", site: "x.example:443", why: "not_allowed" });
    expect(browser.shown?.blocked).toEqual(["fonts.example:443"]);
    await browser.lets(browser.shown!);
    expect(admitted.at(-1)).toMatchObject({ server: own(), allow: ["fonts.example:443"] });
  });

  it("opens the pages again after Servo started again", async () => {
    await run("open", own());
    browser.wasLost();
    expect(browser.shown).toMatchObject({ was: `http://${own()}/`, view: null });
    expect((await run("read")).stderr).toContain("Open it once more");
    await browser.steps("reload");
    await until(() => browser.shown?.tab?.address === `http://${own()}/`);
    expect(admitted.at(-1)).toMatchObject({ address: "127.0.0.1:9" });
  });

  it("closes, and has a limit", async () => {
    await run("open", own());
    for (let at = 1; at < 8; at += 1) browser.plus();
    expect((await run("open", own(), "--new")).stderr).toContain("at most 8");
    expect((await run("close")).stdout).toContain("Closed");
    expect((await run("read")).stderr).toContain("no page is open");
  });
});
