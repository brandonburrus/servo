import type * as Servo from "servo-protocol";
import { type Server as Http, createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { afterAll, afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { Browser } from "../src/model/browser/browser";
import { Marks } from "../src/model/browser/marks";
import type { Wire } from "../src/model/browser/cdp";
import { Sites, addressOf, names } from "../src/model/browser/sites";
import { type Chromium as Views_, type Told, Views } from "../src/model/browser/views";
import { type Server } from "../src/model/server";
import { Keeper } from "../src/model/browser/keeper";
import { Profiles } from "../src/model/browser/profiles";
import type { PanelHost } from "../src/model/quick";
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

const MINE: Servo.BrowserProject = { project: "/work", profile: "project", bytes: 9, cache_bytes: 4 };

/** The app's views, played by tabs of an ordinary Chromium. */
class Played implements Views_ {
  heard: (told: Told) => void = () => {};
  opened: { tab: string; profile: string }[] = [];
  closed: string[] = [];
  /** What was said to do with each file that a page gave. */
  taken: [id: number, isTaken: boolean][] = [];
  neared = 0;
  /** The size that Chromium knows of the next file, and how it goes on once it may come. */
  size: number | null = 12;
  writes = (say: (got: number, is: "loading" | "done" | "stopped") => void) => say(12, "done");
  private given = 0;
  private wires = new Map<string, Wire>();
  constructor(private readonly chromium: Chromium) {}
  nears() {
    this.neared += 1;
  }
  async start(_: object, heard: (told: Told) => void) {
    this.heard = heard;
  }
  async open({ tab, profile }: { tab: string; profile: string }) {
    const wire = await this.chromium.tab();
    this.wires.set(tab, wire);
    this.opened.push({ tab, profile });
    wire.hear((message) => {
      this.heard({ said: { tab, message } });
      const { method, params } = JSON.parse(message);
      if (method !== "Page.downloadWillBegin") return;
      this.heard({ gives: { tab, id: (this.given += 1), name: params.suggestedFilename, address: params.url, size: this.size } });
    });
    this.heard({ opened: { tab } });
  }
  send(tab: string, messages: string[]) {
    for (const it of messages) this.wires.get(tab)!.send(it);
  }
  place() {}
  take(tab: string, id: number, isTaken: boolean) {
    this.taken.push([id, isTaken]);
    const say = (got: number, is: "loading" | "done" | "stopped") => this.heard({ writes: { tab, id, got, size: this.size, is, file: `d${id}` } });
    if (isTaken) this.writes(say);
    else say(0, "stopped");
  }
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
  /** What the last page was asked for with, and what Servo was told about the project's browser. */
  let cookies = "";
  let told: [string, object][] = [];
  /** Which files Servo was asked to put away. */
  let takes: object[] = [];
  let keeps: () => Profiles;
  const shows = vi.fn();
  let last = 0;

  beforeAll(async () => {
    chromium = new Chromium(CHROMIUM!);
    await chromium.starts();
    servers = [0, 1].map((at) => createServer((request, response) => {
      if (request.url === "/file") {
        response.writeHead(200, { "content-type": "application/zip", "content-disposition": "attachment; filename=invoices.zip" });
        return void response.end("twelve bytes");
      }
      cookies = request.headers.cookie ?? "";
      response.writeHead(200, { "content-type": "text/html", ...(request.url === "/sign-in" ? { "set-cookie": "who=sam" } : {}) });
      response.end(`<title>Server ${at}</title><h1>Server ${at}</h1><a href="http://localhost:${ports[1 - at]}/next">Over</a><a href="/file">Export</a><button>Press</button><input type=file><input aria-label=Note>`);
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
        if (["browser.forget", "browser.clear"].includes(method)) return void told.push([method, it]);
        if (method === "browser.projects") return { projects: [{ ...MINE, cookies: ["localhost"], sites: [{ site: "a.example" }] }] };
        if (method === "browser.keep") return void (kept = it.kept);
        if (method === "browser.take") takes.push(it);
        if (method === "browser.take") return { path: `/tmp/s/downloads/${(it as unknown as Servo.TakeDownload).name}` };
        admitted.push(it);
        return { address: "127.0.0.1:9", password: "p", profile: it.server ? `session-${it.server}` : "project" };
      },
      askIn: async (_: string, __: string, it: Servo.AskForBrowser) => (asked.push(it), decision),
    } as unknown as Server;
    kept = { names: 0, opened: 0 };
    told = [];
    takes = [];
    const views = new Views(played, () => server);
    keeps = () => {
      const [main, settings] = [new Set<(said: unknown) => void>(), new Set<(said: unknown) => void>()];
      const window = (own: typeof main, other: typeof main) => ({
        told: (heard: (said: unknown) => void) => void own.add(heard), tell: (said: unknown) => other.forEach((it) => it(said)),
      }) as unknown as PanelHost;
      new Keeper({ server, views, browsers: [browser] }, window(main, settings)).start();
      return new Profiles(server, window(settings, main), () => {});
    };
    begins = () => {
      const it = new Browser({ session: "s", root: "/work", handle: "h", draft: "", marks: new Marks(() => {}), shows }, views, () => server);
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

  const allows = () => {
    decision = { decision: "once" };
  };

  it("gets ready when the owner looks at it, and no more once Chromium runs", async () => {
    browser.nears();
    expect(played.neared).toBe(1);
    await run("open", own());
    browser.nears();
    expect(played.neared).toBe(1);
  });

  it("has no tab any more once Chromium closed it by itself", async () => {
    await run("open", own());
    await run("open", "--new", other());
    const [first, second] = played.opened;
    played.heard({ closed: { tab: second!.tab } });
    expect(browser.leaves.map((it) => it.view)).toEqual([first!.tab]);
    expect((await run("read")).stdout).toContain("Server 0");
    // What the app closed itself is told too, and nobody waits for it.
    played.heard({ closed: { tab: second!.tab } });
    expect(browser.leaves).toHaveLength(1);
  });

  it("downloads what a page gives once the owner allows it, and says where it is", async () => {
    await run("open", own());
    allows();
    const done = await run("click", await refOf("Export"));
    expect(asked.map((it) => it.wants)).toEqual([{ type: "download", address: `http://${own()}/file`, name: "invoices.zip", site: own(), size: 12 }]);
    expect(done).toMatchObject({ exit: 0, stderr: "" });
    expect(done.stdout).toMatch(/^Downloaded "invoices\.zip", 1 KB, to \/tmp\/s\/downloads\/invoices\.zip\n/);
    const { shown } = browser;
    expect(shown!.download).toMatchObject({ is: "done", name: "invoices.zip", size: 12, path: "/tmp/s/downloads/invoices.zip" });
    browser.dropsDownload(shown!);
    expect(shown!.download).toBeNull();
  });

  /** Have the page of the owner's tab give its file, as with a click of theirs when `isAskedFor`. */
  const gives = async (isAskedFor: boolean) => {
    const leaf = browser.shown!;
    vi.spyOn(leaf.tab!, "wasTouched").mockReturnValue(isAskedFor);
    const tab = played.opened.at(-1)!.tab;
    played.heard({ gives: { tab, id: (gaveLast += 1), name: "price.pdf", address: `http://${own()}/file`, size: 12 } });
    return leaf;
  };
  let gaveLast = 100;
  /** A tab that Servo opened, and that the owner has taken. */
  const held = async () => {
    await run("open", own());
    browser.shown!.tab!.take();
  };

  it("has a file that the owner asked for in their Downloads folder, and tells the model nothing", async () => {
    await held();
    played.size = 600_000_000;
    const leaf = await gives(true);
    await until(() => leaf.download?.is === "done");
    expect(leaf.download).toMatchObject({ name: "price.pdf", isOwners: true, path: "/tmp/s/downloads/price.pdf" });
    expect(takes).toEqual([{ file: "d101", name: "price.pdf" }]);
    expect(asked).toEqual([]);
  });

  it("asks the owner about a file that a page gives by itself, and about one at a time", async () => {
    await held();
    const leaf = await gives(false);
    await until(() => leaf.download?.is === "asks");
    await gives(false);
    expect(played.taken).toEqual([[gaveLast, false]]);
    browser.dropsDownload(leaf);
    await until(() => leaf.download === null);
    expect(played.taken).toEqual([[gaveLast, false], [gaveLast - 1, false]]);
    expect(takes).toEqual([]);

    await gives(false);
    await until(() => leaf.download?.is === "asks");
    leaf.wantsFile!(true);
    await until(() => leaf.download?.is === "done");
    expect(takes).toHaveLength(1);
  });

  it("puts what the owner asks for before a file that waits for them, and says when one stopped", async () => {
    await held();
    const leaf = await gives(false);
    await until(() => leaf.download?.is === "asks");
    played.writes = (say) => say(6, "stopped");
    await gives(true);
    await until(() => leaf.download?.is === "failed");
    expect(played.taken).toEqual([[gaveLast - 1, false], [gaveLast, true]]);

    played.writes = (say) => say(6, "loading");
    await gives(true);
    await until(() => leaf.download?.got === 6);
    browser.dropsDownload(leaf);
    await until(() => leaf.download === null);
  });

  it("opens the address of a file, which has no page", async () => {
    await run("open", own());
    allows();
    const done = await run("open", `${own()}/file`);
    expect(done).toMatchObject({ exit: 0, stderr: "" });
    expect(done.stdout).toContain('Downloaded "invoices.zip"');
  });

  it("keeps nothing of a file that the owner refuses", async () => {
    await run("open", own());
    const done = await run("click", await refOf("Export"));
    expect(done.exit).toBe(1);
    expect(done.stderr).toContain('"invoices.zip" was not downloaded: the user did not allow it');
    expect(played.taken).toEqual([[1, false]]);
    expect(browser.shown!.download).toBeNull();
  });

  it("stops a file that is too large, before the question when its size is known", async () => {
    await run("open", own());
    allows();
    played.size = 600_000_000;
    const ref = await refOf("Export");
    expect((await run("click", ref)).stderr).toContain('"invoices.zip" is larger than 500 MB, so it was not downloaded.');
    expect(asked).toEqual([]);
    expect(browser.shown!.download).toMatchObject({ is: "large" });

    played.size = null;
    played.writes = (say) => say(500_000_001, "loading");
    expect((await run("click", ref)).stderr).toContain("is larger than 500 MB");
    expect(asked[0]!.wants).not.toHaveProperty("size");
    expect(played.taken).toEqual([[1, false], [2, true], [2, false]]);
    expect(browser.shown!.download).toMatchObject({ is: "large" });
  });

  it("stops a file when the owner cancels it or the command is stopped", async () => {
    await run("open", own());
    allows();
    played.writes = (say) => say(6, "loading");
    const ref = await refOf("Export");
    const first = run("click", ref);
    await until(() => browser.shown!.download?.got === 6);
    browser.dropsDownload(browser.shown!);
    expect((await first).stderr).toContain("the download was stopped");
    const second = run("click", ref);
    await until(() => browser.shown!.download?.got === 6);
    browser.cancel(last);
    expect((await second).stderr).toContain("the command was stopped");
    expect(browser.shown!.download).toBeNull();
  });

  it("refuses a file that no step of the model asked for", async () => {
    await run("open", own());
    allows();
    const [{ tab }] = played.opened as [{ tab: string }];
    played.heard({ gives: { tab, id: 9, name: "evil\u202Egpj.exe", address: `http://${own()}/file`, size: 1 } });
    expect(asked).toEqual([]);
    expect(played.taken).toEqual([[9, false]]);
    expect(browser.shown!.tab!.did).toContain('"evilgpj.exe" by itself');
  });

  it("tells of the first page that Servo opens, and only of that", async () => {
    await run("open", own());
    await run("open", "--new", own());
    expect(shows).toHaveBeenCalledTimes(1);
    expect(browser.first).toMatchObject({ name: "Server 0", address: `http://${own()}/` });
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

  it("goes where the owner's click leads, and lets no more through for it", async () => {
    await run("open", own());
    const leaf = browser.shown!;
    const wants = (by_click: boolean) => played.heard({ wants: { tab: leaf.view!, address: `http://${other()}/`, by_click } });
    played.heard({ touched: { tab: leaf.view! } });
    wants(false);
    expect(browser.leaves).toHaveLength(1);
    wants(true);
    await until(() => browser.shown!.address === `http://${other()}/`);
    expect(browser.leaves).toHaveLength(2);

    browser.pick(leaf);
    played.heard({ touched: { tab: leaf.view! } });
    await leaf.tab!.cdp.send("Runtime.evaluate", { expression: "document.querySelector('a').click()" });
    await until(() => leaf.address === `http://${other()}/next`);
    expect(admitted.flatMap((it) => it.allow)).toEqual([]);
    // What they type is what they chose.
    await browser.goes(`${other()}/typed`);
    expect(admitted.at(-1)!.allow).toEqual([other()]);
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

  it("deletes what one site saved, and loads its open page again", async () => {
    const mine = browser.plus()!;
    await browser.goes(`${other()}/sign-in`, mine);
    await browser.goes(`${other()}/a`, mine);
    expect(cookies).toBe("who=sam");
    cookies = "none was asked for";
    const profiles = keeps();
    await profiles.read(["/work"]);
    expect(profiles.cookies(profiles.of("/work")!)).toEqual(["localhost"]);
    expect(await profiles.clearSite(profiles.of("/work")!, "localhost")).toBe(true);
    await until(() => cookies === "");
    // Servo still reads it from what Chromium wrote before.
    expect(profiles.of("/work")!.cookies).toEqual(["localhost"]);
    expect(profiles.cookies(profiles.of("/work")!)).toEqual([]);
    // The page that did it is gone, and that of the owner stays.
    expect(played.closed).toEqual([played.opened.at(-1)!.tab]);
    expect(mine.view).toBe(played.opened[0]!.tab);
  });

  it("clears all of a project, whose pages begin again in another profile", async () => {
    const mine = browser.plus()!;
    await browser.goes(other(), mine);
    await run("open", own());
    const profiles = keeps();
    expect(await profiles.clear(MINE)).toBe(true);
    expect(told).toEqual([["browser.clear", { project: "/work" }]]);
    expect(mine).toMatchObject({ isAsleep: true, view: null, address: `http://${other()}/` });
    // The pages of the session's own server are not the project's.
    expect((await run("read")).stdout).toContain("Server 0");
    await browser.stirs(mine);
    await until(() => mine.tab?.address === `http://${other()}/`);
  });

  it("asks again about a site that the owner took back", async () => {
    browser.knows({ permissions: { sites: { project: [other(), "a.example"] } } } as Servo.State);
    expect((await run("open", other())).stderr).toBe("");
    const profiles = keeps();
    await profiles.read(["/work"]);
    await profiles.forget(profiles.of("/work")!, other());
    expect(told).toEqual([["browser.forget", { project: "/work", site: other() }]]);
    expect(browser.sites.allowed).toEqual(["a.example"]);
    await until(() => !admitted.at(-1)!.allow!.includes(other()));
    await run("open", other());
    expect(asked.map((it) => it.wants.type)).toEqual(["site"]);
  });

  it("says why nothing was deleted", async () => {
    const profiles = keeps();
    vi.spyOn(browser, "restarts").mockImplementation(() => {
      throw new Error("It broke");
    });
    expect(await profiles.clear(MINE)).toBe(false);
    expect(profiles.problems.get("/work")?.message).toBe("It broke");
  });

  it("closes, and has a limit", async () => {
    await run("open", own());
    for (let at = 1; at < 8; at += 1) browser.plus();
    expect((await run("open", own(), "--new")).stderr).toContain("at most 8");
    expect((await run("close")).stdout).toContain("Closed");
    expect((await run("read")).stderr).toContain("no page is open");
  });
});
