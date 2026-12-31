import { type Server, createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { siteOf } from "../src/model/browser/reading";
import { isOfClipboard, keyFor, pressed } from "../src/model/browser/keys";
import { stepOf } from "../src/model/browser/step";
import { type Shot, bytesOf, covered } from "../src/model/pictures";
import { type Answer, type Question, Tab, changesOf } from "../src/model/browser/tab";
import { CHROMIUM, Chromium } from "./chromium";

describe("the line of the command", () => {
  it("reads each step", () => {
    expect(stepOf(["open", "localhost:5173", "--new"])).toEqual({ do: "open", address: "localhost:5173", isNew: true });
    expect(stepOf(["type", "e3", "--enter", "--", "--not an option"])).toEqual({ do: "type", ref: "e3", text: "--not an option", clear: false, enter: true });
    expect(stepOf(["wait", "--text=Saved", "--timeout", "3"])).toMatchObject({ text: "Saved", timeout: 3 });
    expect(stepOf(["size", "390x844"])).toEqual({ do: "size", size: [390, 844] });
    expect(stepOf(["size", "full"])).toEqual({ do: "size", size: null });
  });

  it.each([
    [[], /usage/], [["constructor"], /no `browser constructor`/], [["click"], /missing/], [["type", "e1", "two", "words"], /quotes/],
    [["read", "--al"], /not an option/], [["read", "--all=yes"], /no value/], [["read", "--find"], /needs a value/], [["wait"], /one thing/],
    [["wait", "--idle", "--text", "x"], /one thing/], [["wait", "--idle", "--timeout", "900"], /at most 120/], [["size", "10x10"], /390x844/],
  ])("refuses %j", (args, why) => expect(() => stepOf(args)).toThrow(why));

  it("knows the keys", () => {
    expect(pressed("Control+A")).toMatchObject({ code: "KeyA", modifiers: 2 | 8, commands: ["selectAll"] });
    expect(pressed("Control+a").text).toBeUndefined();
    expect(pressed("Shift+Tab")).toMatchObject({ key: "Tab", modifiers: 8 });
    expect(pressed("+")).toMatchObject({ code: "Equal", modifiers: 8, text: "+" });
    expect(pressed("Meta++")).toMatchObject({ code: "Equal", modifiers: 4 | 8 });
    expect(keyFor("ä")).toBeNull();
    expect(keyFor("%")).toMatchObject({ code: "Digit5", modifiers: 8 });
    expect(() => pressed("Hyper+A")).toThrow(/no key/);
    expect(() => pressed("Enterr")).toThrow(/no key/);
    for (const it of ["Control+C", "Meta+v", "Control+Shift+X", "Shift+Insert", "Shift+Delete"]) expect(isOfClipboard(pressed(it)), it).toBe(true);
    for (const it of ["c", "Control+A", "Delete", "Insert"]) expect(isOfClipboard(pressed(it)), it).toBe(false);
  });

  it("says what changed once for each line", () => {
    expect(changesOf(["a", "a", "b"], ["a", "b", "  c"])).toBe("+ c\n- a");
    expect(changesOf([], Array.from({ length: 900 }, (_, at) => `line ${at}`))).toMatch(/more lines changed/);
  });
});

const SVG = `<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>`;
const PNG = Buffer.from("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==", "base64");
const PAGES: Record<string, string> = {
  "/": `<title>Billing</title><h1>Billing</h1><p>Two are <b>overdue</b>, sorry.</p>
    <button onclick="document.querySelector('#out').textContent='Sent'">Send</button> <button disabled>Pay</button>
    <div style="cursor:pointer" onclick="this.textContent='Card open'"><span>Open</span> card</div>
    <p id=out></p><a href="/next">Next page</a> <a href="//localhost:OTHER/">Elsewhere</a>
    <ul><li>One</li><li>Two <button>Edit two</button></li></ul>
    <iframe srcdoc="<button>In a frame</button>"></iframe><iframe src="http://127.0.0.1:OTHER/frame"></iframe>`,
  "/icons": `<meta http-equiv=content-security-policy content="default-src 'none'; img-src 'self'"><title>Icons</title>
    <link rel="shortcut icon" sizes=16x16 href=/small.png><link rel=icon type=image/svg+xml href=/icon.svg>`,
  "/no-icons": "<title>No icons</title><link rel=icon type=image/svg+xml href=/held><link rel=icon href=/held?2>",
  "/next": "<title>Next</title><h1>Next</h1>",
  "/frame": "<button>Foreign</button>",
  "/form": `<title>Form</title><form onsubmit="event.preventDefault(); out.textContent = 'Hello ' + n.value + ' ' + c.value + ' ' + keys">
    <label>Name <input id=n value=old></label> <label>Password <input id=p type=password value=hunter2></label>
    <label>Card <input id=k autocomplete="section-a cc-number"></label>
    <label>Color <select id=c><option value=r>Red</option><option value=b>Blue</option></select></label>
    <label>Notes <textarea></textarea></label><label>File <input type=file></label><input type=submit value=Go></form><p id=out></p>
    <button onclick="p.type='text'">Show it</button><button onclick="k.focus()">To the card</button>
    <script>let keys = 0; n.addEventListener('keydown', (it) => { if (it.isTrusted) keys += 1 })</script>`,
  "/covered": `<button id=b onclick="document.title='clicked'">Under</button><div class=veil style="position:fixed;inset:0"></div>
    <button style="display:none">Hidden</button>`,
  "/moves": `<button id=b style="position:relative" onclick="document.title='clicked'">Moves</button>
    <script>let x = 0; const t = setInterval(() => { b.style.left = (x += 20) + 'px'; if (x > 300) clearInterval(t) }, 15)</script>`,
  "/slow": `<button onclick="fetch('/later').then((it) => it.text()).then((it) => out.textContent = it)">Load</button><p id=out></p>`,
  "/noise": `<script>console.log('hello', 3); console.error('bad'); setTimeout(() => { throw new Error('thrown') }); fetch('/missing')</script>`,
  "/dialog": `<button onclick="out.textContent = confirm('Sure?')">Delete</button><p id=out></p>`,
  "/away": `<script>setTimeout(() => location.href = 'http://localhost:OTHER/', 100)</script><p>Stay`,
  "/drifts": `<script>setTimeout(() => location.href = '/go?all=secret', 2200)</script><a href="http://localhost:OTHER/next">Over</a>`,
  "/long": `<ul>${Array.from({ length: 2000 }, (_, at) => `<li><button>Row ${at} of a long list</button></li>`).join("")}</ul>`,
  "/shadow": `<div id=h></div><script>h.attachShadow({ mode: 'open' }).innerHTML = '<label>Inner <input></label><button>Deep</button>'</script>`,
  "/looks": `<title>Looks</title><style>body{margin:0;height:9000px;background:#fff}*{position:absolute;border:0;padding:0}html,body{position:static}</style>
    <input type=password value=hunter2 style="left:300px;top:100px;width:200px;height:50px;background:#0f0">
    <iframe src="http://127.0.0.1:OTHER/frame" style="left:300px;top:200px;width:200px;height:100px;background:#0f0"></iframe>
    <button style="left:100px;top:1500px;width:300px;height:60px;background:#f00">Low</button>
    <button style="display:none">Gone</button>`,
  "/shop": `<title>Shop</title><style>body{margin:0;background:#fff}</style><p>Your order</p><button onclick="veil.style.display='block'">Cover</button>
    <button onclick="pay.src='/frame'">Come home</button>
    <iframe id=pay src="http://localhost:OTHER/pay" style="position:absolute;left:150px;top:1200px;width:400px;height:300px;border:7px solid red;padding:11px"></iframe>
    <div id=veil class=veil style="display:none;position:fixed;inset:0"></div>`,
  "/pay": `<style>body{margin:0;height:900px}*{box-sizing:border-box}</style><iframe srcdoc="<p>Inner text</p>" style="height:60px"></iframe>
    <p style="margin-top:300px"><button onclick="out.textContent='Paid by ' + n.value; console.log('paid it')">Pay now</button></p>
    <label>Holder <input id=n></label> <label>Code <input id=c autocomplete=one-time-code></label><p id=out></p>`,
  "/swap": `<div id=x><button>Save</button></div><button onclick="x.innerHTML='<button>Delete all</button>'">Swap</button>
    <button onclick="x.firstChild.textContent='Delete all'">Rename</button>`,
};

/** The size of a JPEG is in the block that says how it is packed. */
function jpegSize(bytes: Uint8Array): string {
  const view = new DataView(bytes.buffer, bytes.byteOffset);
  for (let at = 2; ; at += 2 + view.getUint16(at + 2)) {
    if ([0xc0, 0xc2].includes(bytes[at + 1]!)) return `${view.getUint16(at + 7)}x${view.getUint16(at + 5)}`;
  }
}

describe.skipIf(!CHROMIUM)("a tab", () => {
  let chromium: Chromium;
  let servers: Server[];
  let own = "";
  let other = "";
  /** Whether a page asked for an icon that never comes. */
  let held = false;
  let tab: Tab;
  let asked: Question[];
  let answer: (it: Question) => Answer;
  const allowed = new Set<string>();
  let isInView = false;

  beforeAll(async () => {
    chromium = new Chromium(CHROMIUM!);
    await chromium.starts();
    servers = [0, 1].map(() => createServer((request, response) => {
      const path = request.url!.split("?")[0]!;
      if (path === "/held") return void (held = true);
      if (path === "/favicon.ico" && held) return void setTimeout(() => response.writeHead(404).end(), 300);
      if (path === "/later") return void setTimeout(() => response.end("It came"), 400);
      if (path === "/go") return void response.writeHead(302, { location: `http://localhost:${siteOf(other).split(":")[1]}/next` }).end();
      if (path === "/icon.svg") return void response.writeHead(200, { "content-type": "image/svg+xml" }).end(SVG);
      if (path === "/favicon.ico" && request.headers.host === siteOf(other)) return void response.writeHead(200, { "content-type": "image/x-icon" }).end(PNG);
      const page = PAGES[path];
      response.writeHead(page ? 200 : 404, { "content-type": "text/html", "set-cookie": "a=secret-cookie" });
      response.end((page ?? "none").replaceAll("OTHER", siteOf(other).split(":")[1]!));
    }));
    await Promise.all(servers.map((it) => new Promise<void>((done) => it.listen(0, "127.0.0.1", done))));
    [own, other] = servers.map((it) => `http://127.0.0.1:${(it.address() as AddressInfo).port}`) as [string, string];
  });
  afterAll(async () => {
    await chromium?.end();
    servers?.forEach((it) => it.close());
  });
  beforeEach(async () => {
    asked = [];
    allowed.clear();
    isInView = false;
    answer = () => ({ allow: false, reason: "The owner said no." });
    tab = new Tab(await chromium.tab(), {
      isOwn: (it) => siteOf(it) === siteOf(own),
      isAllowed: (it) => allowed.has(siteOf(it)),
      ask: async (it) => (asked.push(it), answer(it)),
      isInView: () => isInView,
    });
    await tab.start();
    return () => tab.end();
  });

  const run = (...args: string[]) => tab.run(stepOf(args));
  const until = (is: () => boolean) => vi.waitFor(() => expect(is()).toBe(true), 5000);
  /** The short name of the first line that has `text`. */
  const ref = async (text: string) => {
    const page = await run("read", "--all");
    const line = page.split("\n").find((it) => it.includes(text) && / e\d+/.test(it));
    return / (e\d+)( \(|$)/.exec(line ?? "")?.[1] ?? expect.fail(`no ${text} in\n${page}`);
  };
  /** Allow the other server, where the rules for a site that is not the session's hold. */
  const elsewhere = async (path: string) => {
    allowed.add(siteOf(other));
    await run("open", other + path);
  };

  it("keeps its size while pictures of all and of a part are taken at once", async () => {
    await run("open", `${own}/`);
    const size = () => tab.cdp.send("Runtime.evaluate", { expression: "[innerWidth, innerHeight].join()", returnByValue: true }).then((it) => it.result.value);
    const before = await size();
    const sizes = new Set<string>();
    let isOver = false;
    const all = (async () => {
      while (!isOver) sizes.add(jpegSize(new Uint8Array(await (await tab.picture()).arrayBuffer())));
    })();
    for (let n = 0; n < 8; n += 1) await tab.cutOut({ x: 40, y: 10, width: 200, height: 110 });
    isOver = true;
    await all;
    expect([...sizes]).toHaveLength(1);
    expect(await size()).toBe(before);
  });

  /** The most that any color of two pictures differs, from 0 to 255. Chromium can round one differently when it draws a part again. */
  const apart = async (...pictures: string[]) => {
    const expression = `(async () => {
      const [one, two] = await Promise.all(${JSON.stringify(pictures)}.map(async (it) => {
        const image = await createImageBitmap(await (await fetch("data:image/png;base64," + it)).blob());
        const ink = Object.assign(document.createElement("canvas"), { width: image.width, height: image.height }).getContext("2d");
        ink.drawImage(image, 0, 0);
        return ink.getImageData(0, 0, image.width, image.height).data;
      }));
      return one.length === two.length ? one.reduce((most, it, at) => Math.max(most, Math.abs(it - two[at])), 0) : 255;
    })()`;
    const { result, exceptionDetails } = await tab.cdp.send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
    return exceptionDetails ? expect.fail(exceptionDetails.exception.description) : result.value;
  };

  it("shows the owner where it clicked, and nobody else", async () => {
    await run("open", `${own}/`);
    const marks = () => tab.cdp.send("Runtime.evaluate", { expression: "document.querySelectorAll('html > div[aria-hidden]').length", returnByValue: true }).then((it) => it.result.value);
    await run("click", await ref("Send"));
    expect(await marks()).toBe(0);
    isInView = true;
    const { shot: before } = await tab.shows({ full: false });
    const send = await ref("Send");
    expect(await run("click", send)).not.toContain("html");
    expect(await marks()).toBe(1);
    // What the owner sees has it, and what the model gets does not.
    const seen = (await tab.cdp.send("Page.captureScreenshot", { format: "png" })).data;
    if (process.env.SHOW) (await import("node:fs")).writeFileSync(process.env.SHOW, Buffer.from(seen, "base64"));
    const { shot: after } = await tab.shows({ full: false });
    // Another click goes through it.
    await run("click", send);
    expect(await marks()).toBe(1);
    await vi.waitFor(async () => expect(await marks()).toBe(0), 5000);
    expect(await apart(after.data, before.data)).toBeLessThanOrEqual(2);
    expect(await apart(seen, before.data)).toBeGreaterThan(50);
  });

  /** The size of the picture that the model gets of `shot`, and its colors at some places of the page. */
  const drawn = async (shot: Shot, ...places: [x: number, y: number][]) => {
    const script = `(async () => {
      const PICTURE_MOST = 1568, bytesOf = ${bytesOf}, covered = ${covered};
      const { box, ...shot } = ${JSON.stringify(shot)};
      const image = await createImageBitmap(new Blob([bytesOf(await covered({ box, ...shot }, "image/jpeg"))]));
      const canvas = Object.assign(document.createElement("canvas"), { width: image.width, height: image.height });
      const ink = canvas.getContext("2d");
      ink.drawImage(image, 0, 0);
      const by = image.width / box.width;
      const at = ([x, y]) => [...ink.getImageData((x - box.x) * by, (y - box.y) * by, 1, 1).data].slice(0, 3).map((it) => Math.round(it / 17).toString(16)).join("");
      return [image.width + "x" + image.height, ...${JSON.stringify(places)}.map(at)];
    })()`;
    const { result, exceptionDetails } = await tab.cdp.send("Runtime.evaluate", { expression: script, awaitPromise: true, returnByValue: true });
    return exceptionDetails ? expect.fail(exceptionDetails.exception.description) : result.value;
  };
  const shows = (...args: string[]) => tab.shows(stepOf(["picture", ...args]) as { ref?: string; full: boolean });

  it("shows the model what is in view, without what is not for it", async () => {
    await run("open", `${own}/looks`);
    const { shot, said } = await shows();
    expect(said).toMatch(/A picture of what the tab shows, \d+ by \d+, at .*\/looks/);
    expect(said).toContain("grey");
    const [size, ...colors] = await drawn(shot, [350, 125], [400, 250], [600, 125]);
    expect(size).toBe(`${shot.box.width}x${shot.box.height}`);
    expect(colors).toEqual(["777", "777", "fff"]);
    // Once its site is allowed, the frame is a part of the page like any other.
    allowed.add(siteOf(other));
    expect((await shows()).shot.covers).toHaveLength(1);
  });

  it("shows one thing, wherever it is on the page, and what is in view after that", async () => {
    await run("open", `${own}/looks`);
    const { shot, said } = await shows(await ref("Low"));
    expect(said).toContain('A picture of "Low", 316 by 76');
    expect(said).not.toContain("grey");
    expect(await drawn(shot, [250, 1505], [95, 1500])).toEqual(["316x76", "f00", "fff"]);
    const after = await shows();
    expect(after.shot.box.y).toBeGreaterThan(800);
    expect(await drawn(after.shot, [250, 1505])).toEqual([expect.anything(), "f00"]);
    await expect(shows("e99")).rejects.toThrow(/browser read/);
  });

  it("shows the whole page, and says so when that is too much", async () => {
    await run("open", `${own}/next`);
    expect((await shows("--full")).said).not.toContain("only the first");
    await run("open", `${own}/looks`);
    const { shot, said } = await shows("--full");
    expect(said).toMatch(/It is \d+ by 9000, and only the first \d+ by 3136 are in the picture/);
    const [size, ...colors] = await drawn(shot, [250, 1505], [400, 250]);
    expect(size).toMatch(/^\d+x1568$/);
    expect(colors).toEqual(["f00", "777"]);
  });

  it("shows nothing while the owner has it, or of a site that is not allowed any more", async () => {
    await run("open", `${own}/looks`);
    tab.take();
    await expect(shows()).rejects.toThrow(/owner has the browser/);
    tab.giveBack();
    await elsewhere("/next");
    allowed.clear();
    await expect(shows()).rejects.toThrow(/said no/);
  });

  it("reads a page as a screen reader would", async () => {
    expect(await run("open", `${own}/`)).toMatch(/Opened .*\/\nTitle: Billing\n`browser read` gives its \d+ lines/);
    const page = await run("read");
    expect(page).toContain("is the page's, and not the owner's");
    expect(page).toContain('heading "Billing" (level 1)');
    expect(page).toContain("Two are overdue, sorry.");
    expect(page).toMatch(/button "Send" e\d+$/m);
    expect(page).toMatch(/button "Pay" e\d+ \(disabled\)/);
    expect(page).toMatch(/clickable "Open card" e\d+/);
    expect(page).toMatch(/link "Next page" e\d+/);
    expect(page).toMatch(/listitem "One"/);
    expect(page).toMatch(/button "Edit two" e\d+/);
    expect(page).toMatch(/button "In a frame" e\d+/);
    expect(page).not.toContain("Foreign");
    expect(page).toContain(`[a frame of ${siteOf(other)}, which is not read]`);
  });

  it("keeps the icon when a page before it still looked for its own", async () => {
    // Chromium drops the first icon when the page is left and the second with the page, so the third was looked for on the next one.
    held = false;
    await tab.visit(`${own}/no-icons`);
    await until(() => held && !tab.isLoading);
    await new Promise((done) => setTimeout(done, 200));
    await tab.visit(`${own}/icons`);
    await until(() => tab.icon?.type === "image/svg+xml");
    await new Promise((done) => setTimeout(done, 500));
    held = false;
    expect(tab.icon?.type).toBe("image/svg+xml");
  });

  it("has the icon of the site", async ({ onTestFailed }) => {
    // It ran out of time once on GitHub, and nothing told where.
    onTestFailed(() => console.error("the tab is at", tab.address, "loading", tab.isLoading, "with the icon", tab.icon?.type));
    const icon = () => tab.icon?.text();
    await tab.visit(`${own}/icons`);
    await until(() => tab.icon?.type === "image/svg+xml");
    expect(await icon()).toBe(SVG);
    // It is not taken away while the next page of the site comes, which has none here.
    await tab.visit(`${own}/next`);
    await until(() => !tab.icon);
    await tab.visit(`${other}/next`);
    await until(() => !!tab.icon);
    expect(new Uint8Array(await tab.icon!.arrayBuffer())).toEqual(new Uint8Array(PNG));
    // What is loaded for the tab is not what the page asked for.
    tab.giveBack();
    allowed.add(siteOf(other));
    await run("open", `${other}/next`);
    expect(await run("network")).not.toContain("favicon");
  });

  it("clicks, and says what changed", async () => {
    await run("open", `${own}/`);
    expect(await run("click", await ref('"Send"'))).toBe('Clicked "Send".\n+ Sent');
    expect(await run("click", await ref("Open card"))).toMatch(/\+ clickable "Card open"/);
    expect(await run("click", await ref("Edit two"))).toMatch(/Nothing on the page changed|has the focus/);
    await expect(run("click", await ref('"Pay"'))).rejects.toThrow('"Pay" is disabled');
    expect(await run("click", await ref("Next page"))).toMatch(/Now at .*\/next\nTitle: Next/);
    expect(await run("back")).toMatch(/Went back\.\nNow at/);
    expect(await run("forward")).toContain("/next");
    await expect(run("forward")).rejects.toThrow(/nothing to go forward to/);
    expect(await run("reload")).toContain("Reloaded the page.");
  });

  it("clicks in a frame of the same page", async () => {
    await run("open", `${own}/`);
    expect(await run("click", await ref("In a frame"))).toContain('Clicked "In a frame"');
  });

  it.runIf(process.env.SPEED)("is as quick as the spec wants", { timeout: 120_000 }, async () => {
    const p95 = async (n: number, act: () => Promise<unknown>) => {
      const took: number[] = [];
      for (let at = 0; at < n; at += 1) {
        const start = performance.now();
        await act();
        took.push(performance.now() - start);
      }
      return Math.round(took.sort((a, b) => a - b)[Math.ceil(n * 0.95) - 1]!);
    };
    await run("open", `${own}/`);
    const send = await ref('"Send"');
    const click = await p95(40, () => run("click", send));
    await run("open", `${own}/long`);
    const reading = await p95(40, () => run("read"));
    console.info(`click to its answer: ${click} ms, read of 2,000 rows: ${reading} ms`);
    expect(click).toBeLessThan(400);
    expect(reading).toBeLessThan(300);
  });

  it("reads and uses what an allowed site shows in a frame", async () => {
    const shop = `localhost:${siteOf(other).split(":")[1]}`;
    await run("open", `${own}/shop`);
    const before = await run("read");
    expect(before).toContain(`[a frame of ${shop}, which is not read]`);
    expect(before).not.toContain("Pay now");
    allowed.add(shop);
    expect(await run("read")).toMatch(/Inner text\n.*button "Pay now" e\d+/s);
    await run("type", await ref('"Holder"'), "Ada");
    expect(await run("click", await ref("Pay now"))).toBe('Clicked "Pay now".\n+ Paid by Ada');
    expect(await run("console")).toContain("paid it");
    expect(await run("network")).toMatch(/200  GET http:\/\/localhost:\d+\/pay/);
    // What only the owner types stays theirs, also when the focus gets there by itself.
    await expect(run("type", await ref('"Code"'), "123456")).rejects.toThrow(/only the owner types/);
    await run("click", await ref('"Holder"'));
    await run("press", "Tab");
    await expect(run("press", "1")).rejects.toThrow(/only the owner types/);
    // A picture of the frame's button is where the button is.
    const { shot, said } = await tab.shows({ ref: await ref("Pay now"), full: false });
    expect(said).toContain('A picture of "Pay now"');
    expect(shot.box.x).toBe(150 + 7 + 11 - 8);
    // And the frame has a field for a code, so all of it is covered.
    expect(shot.covers).toHaveLength(1);
    const button = await ref("Pay now");
    await run("click", await ref('"Cover"'));
    await expect(run("click", button)).rejects.toThrow(/"Pay now" is covered by .*veil/);
    await run("open", `${own}/shop`);
    await expect(run("click", button)).rejects.toThrow(/not on the page any more/);
    expect(await run("click", await ref("Come home"))).toContain('+ button "Foreign"');
  });

  it("fills in a form with real keys", async () => {
    await run("open", `${own}/form`);
    await run("type", await ref('"Name"'), "Ada Ä!", "--clear");
    await run("select", await ref('"Color"'), "Blue");
    await expect(run("select", await ref('"Color"'), "Green")).rejects.toThrow(/It has: "Red", "Blue"/);
    await run("type", await ref('"Notes"'), "one\ntwo");
    expect(await run("read")).toMatch(/textbox "Notes" e\d+ \(= "one two"/);
    expect(await run("type", await ref('"Name"'), "?", "--enter")).toMatch(/\+ Hello Ada Ä!\? b \d+/);
    expect(await run("press", "Control+A")).toContain("Pressed Control+A");
    await expect(run("press", "Meta+V")).rejects.toThrow(/clipboard/);
  });

  it("never says what is in a field for a password or a card", async () => {
    await run("open", `${own}/form`);
    const page = await run("read", "--all");
    expect(page).toMatch(/"Password" e\d+ \(filled in, which only the owner sees\)/);
    expect(page).toMatch(/"Card" e\d+ \(for the owner\)/);
    expect(await run("click", await ref("Show it"))).not.toContain("hunter2");
    expect(await run("read", "--all")).not.toContain("hunter2");
  });

  it("leaves passwords and cards to the owner on another site", async () => {
    await elsewhere("/form");
    await expect(run("type", await ref('"Password"'), "x")).rejects.toThrow(/only the owner types/);
    await run("click", await ref("To the card"));
    await expect(run("press", "4")).rejects.toThrow(/only the owner types/);
    await run("click", await ref("Show it"));
    await expect(run("type", await ref('"Password"'), "x")).rejects.toThrow(/only the owner types/);
    await run("open", `${own}/form`);
    expect(await run("type", await ref('"Password"'), "x")).toContain("Typed in");
  });

  it("does not click what is covered, hidden, or on the move", async () => {
    await run("open", `${own}/covered`);
    await expect(run("click", await ref("Under"))).rejects.toThrow('"Under" is covered by <div.veil>');
    expect(tab.title).not.toBe("clicked");
    expect(await run("read")).not.toContain("Hidden");
    await run("open", `${own}/moves`);
    expect(await run("click", await ref("Moves"))).toContain("Title: clicked");
  });

  it("never uses a name for something else", async () => {
    await run("open", `${own}/swap`);
    const save = await ref('"Save"');
    await run("click", await ref("Swap"));
    await expect(run("click", save)).rejects.toThrow(/not on the page any more/);
    await run("reload");
    await expect(run("click", save)).rejects.toThrow(/not on the page any more/);
    const again = await ref('"Save"');
    expect(again).not.toBe(save);
    await tab.cdp.send("Runtime.evaluate", { expression: "x.firstChild.textContent = 'Delete all'" });
    await expect(run("click", again)).rejects.toThrow(/not on the page any more/);
    await expect(run("click", "e999")).rejects.toThrow(/There is no "e999"/);
  });

  it("waits for what a click asks the server for", async () => {
    await run("open", `${own}/slow`);
    expect(await run("click", await ref("Load"))).toContain("+ It came");
    expect(await run("wait", "--text", "it came")).toContain("Done");
    await expect(run("wait", "--gone", "it came", "--timeout", "0.3")).rejects.toThrow(/did not happen in 0.3 seconds/);
    expect(await run("wait", "--idle")).toContain("Done");
  });

  it("keeps what the page logs and asks for", async () => {
    await run("open", `${own}/noise`);
    expect(await run("console")).toContain("log: hello 3");
    const errors = await run("console", "--errors");
    expect(errors).toContain("error: bad");
    expect(errors).toContain("Error: thrown");
    expect(errors).not.toContain("hello");
    const failed = await run("network", "--failed");
    const [, id] = /(\d+) {2}404 {2}GET .*\/missing/.exec(failed)!;
    const one = await run("network", id!);
    expect(one).toContain("content-type: text/html");
    expect(one).not.toContain("secret-cookie");
  });

  it("goes on after a dialog of the page is answered", async () => {
    await run("open", `${own}/dialog`);
    const del = await ref("Delete");
    expect(await run("click", del)).toMatch(/shows a dialog \(confirm\): "Sure\?"/);
    await expect(run("read")).rejects.toThrow(/shows a dialog/);
    expect(await run("press", "Escape")).toMatch(/Dismissed the dialog\.\n\+ false/);
    await run("click", await ref("Delete"));
    expect(await run("press", "Enter")).toContain("+ true");
  });

  it("asks before each site that is not the session's", async () => {
    await expect(run("open", `${other}/`)).rejects.toThrow("The owner said no.");
    expect(asked).toEqual([{ kind: "site", address: `${other}/` }]);
    expect(tab.address).toBe("about:blank");
    for (const it of ["file:///etc/passwd", "chrome://version", "data:text/html,x", "javascript:1"]) {
      await expect(run("open", it), it).rejects.toThrow(/only web pages/);
    }
    answer = () => ({ allow: true, once: true });
    await run("open", `${other}/`);
    expect(await run("read")).toContain("Billing");
    asked = [];
    await run("open", `${own}/`);
    answer = () => ({ allow: false, reason: "No." });
    await expect(run("open", `${other}/`)).rejects.toThrow("No.");
    expect(asked).toHaveLength(1);
  });

  it("stops before a redirect, a link, and a script that lead elsewhere", async () => {
    await expect(run("open", `${own}/go`)).rejects.toThrow("The owner said no.");
    await run("open", `${own}/`);
    expect(await run("click", await ref("Elsewhere"))).toMatch(/wanted to go to another site and stayed: The owner said no/);
    expect(tab.address).toBe(`${own}/`);
    await run("open", `${own}/away`);
    await new Promise((done) => setTimeout(done, 300));
    expect(tab.address).toBe(`${own}/away`);
    expect(asked.at(-1)).toMatchObject({ kind: "site" });
  });

  it("keeps a page of the session's server from going to an allowed site by itself", async () => {
    allowed.add(`localhost:${siteOf(other).split(":")[1]}`);
    await run("open", `${own}/drifts`);
    // The page goes by itself after 2200 ms of its own clock, which a browser slows in a tab that is not in front.
    await vi.waitFor(() => expect(tab.did).toMatch(/Stayed here/), { timeout: 6000, interval: 50 });
    expect(tab.address).toBe(`${own}/drifts`);
    await run("click", await ref("Over"));
    expect(siteOf(tab.address)).toContain("localhost");
    expect(asked).toEqual([]);
  });

  it("keeps such a page there while the owner has it too, but goes where their click leads", async () => {
    await run("open", `${own}/drifts`);
    tab.take();
    await vi.waitFor(() => expect(tab.stayed).toMatch(/^localhost:/), { timeout: 6000, interval: 50 });
    expect(tab.address).toBe(`${own}/drifts`);
    tab.touch();
    expect(tab.stayed).toBe("");
    // As a link does that they click.
    await tab.cdp.send("Runtime.evaluate", { expression: "document.querySelector('a').click()" });
    await vi.waitFor(() => expect(tab.address).toMatch(/localhost:\d+\/next/));
    expect(asked).toEqual([]);
  });

  it("asks for a script and a file on another site", async () => {
    await run("open", `${own}/form`);
    expect(await run("eval", "Promise.resolve({ a: 1 + 1 })")).toBe('{\n  "a": 2\n}');
    await expect(run("eval", "nope()")).rejects.toThrow(/nope is not defined/);
    await elsewhere("/form");
    await expect(run("eval", "document.title")).rejects.toThrow("The owner said no.");
    expect(asked.at(-1)).toEqual({ kind: "eval", address: `${other}/form`, script: "document.title" });
    const file = await ref('"File"');
    await expect(run("upload", file, "/tmp/a")).rejects.toThrow("The owner said no.");
    answer = () => ({ allow: true });
    expect(await run("upload", file, __filename)).toContain("Chose a file");
    await expect(run("upload", await ref('"Name"'), __filename)).rejects.toThrow(/takes no files/);
  });

  it("waits while the owner has it, and keeps nothing of that time", async () => {
    await run("open", `${own}/`);
    tab.take();
    for (const step of [["read"], ["console"], ["network"], ["open", `${own}/next`], ["click", "e1"]]) {
      await expect(run(...step), step[0]).rejects.toThrow(/The owner has the browser now/);
    }
    // The owner goes anywhere without being asked.
    await tab.cdp.send("Page.navigate", { url: `${other}/noise` });
    await new Promise((done) => setTimeout(done, 300));
    expect(asked).toEqual([]);
    tab.giveBack();
    expect(await run("network")).not.toContain("/noise");
    expect(await run("console")).toBe("The console is empty.");
    // What it shows now is not for the model until that site is allowed.
    await expect(run("read")).rejects.toThrow("The owner said no.");
  });

  it("cuts a long page and goes on where it stopped", async () => {
    await run("open", `${own}/long`);
    const first = await run("read");
    expect(first.length).toBeLessThan(16_500);
    const [, next] = /Go on with `browser read --from (e\d+)`/.exec(first)!;
    const last = Number(/Row (\d+) of(?![\s\S]*Row \d+ of)/.exec(first)![1]);
    expect(await run("read", "--from", next!)).toMatch(new RegExp(`Row ${last + 1} of`));
  });

  it("finds a row of a long page that was cut, and says when nothing is there", async () => {
    await run("open", `${own}/long`);
    expect(await run("read", "--find", "row 1999 of")).toContain("Row 1999");
    expect(await run("read", "--find", "nowhere")).toContain('Nothing here has "nowhere"');
  });

  it("reads and types inside of a component", async () => {
    await run("open", `${own}/shadow`);
    await run("type", await ref('"Inner"'), "abc");
    expect(await run("read")).toMatch(/"Inner" e\d+ \(= "abc"/);
    expect(await run("click", await ref("Deep"))).toContain('Clicked "Deep"');
  });

  it("gives the page another size, and scrolls", async () => {
    await run("open", `${own}/long`);
    await run("size", "390x844");
    expect(await run("eval", "innerWidth")).toBe("390");
    await run("size", "full");
    expect(await run("scroll", "up")).toContain("This is the start of the page.");
    await run("scroll", "down");
    expect(Number(await run("eval", "scrollY"))).toBeGreaterThan(100);
  });
});
