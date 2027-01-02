import { writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { expect, test } from "vitest";
import { type App, inApp } from "./app";

/** Canvases with a real Servo: what the model shows, and what a page can't do. */

const PAGE = `<!doctype html><title>Costs</title><script src="rows.js"></script><h1>Costs</h1><div id="at">none</div><a href="https://example.com/a?b=1">More</a>
<script>document.getElementById("at").textContent = rows.join(" and ") + ", sorted by " + (servo.saved?.sort ?? "name"); servo.save({ sort: "cost" });</script>`;
/** What the last command that ran in the session printed, as the model got it. */
const heard = (app: App) => {
  const { messages } = JSON.parse(app.world.requests().at(-1)!) as { messages: { role: string; content: unknown }[] };
  return messages.filter((it) => it.role === "tool").map((it) => (typeof it.content === "string" ? it.content : JSON.stringify(it.content))).at(-1) ?? "";
};

test("the model shows a page, hears how it went, replaces it, and reads what it says", () =>
  inApp({
    files: { "costs.html": PAGE, "rows.js": 'const rows = ["tea", "milk"];', "next.html": "<title>Costs</title>\n<h1>Next</h1>\n<script>missing.thing()</script>" },
    replies: [
      { run: ["canvas show costs.html"] }, { text: "Here it is." },
      { run: ["canvas read costs"] }, { text: "I read it." },
      { run: ["canvas show next.html --name costs"] }, { text: "I changed it." },
    ],
  }, async (app) => {
    await app.send("Show the costs");
    await app.says("Here it is.");
    expect(heard(app)).toContain('Shown as "costs"');
    // The first one opens the panel. Nothing is in its frame that a test could look into from here, so the model reads it.
    await app.box("aside .segs .sg.on", "Costs");
    await app.box(".cv iframe");
    await app.box(".cvk", "Costs");
    await app.send("Read it");
    await app.says("I read it.");
    expect(heard(app)).toContain("tea and milk, sorted by name");
    await app.send("Change it");
    await app.says("I changed it.");
    expect(heard(app)).toMatch(/line 3|page:3/);
    await app.box(".cvb .tx", "1 error");

    await app.click('aside button[aria-label="Close Costs"]');
    await app.gone(".cv.on iframe");
    await app.click('aside button[aria-label="Open a tab"]');
    await app.click('aside .pop [role="menuitem"]', "Costs");
    await app.box(".cv.on iframe");
  }));

/** What the last message of the owner's came with. */
const sent = (app: App) => {
  const { messages } = JSON.parse(app.world.requests().at(-1)!) as { messages: { role: string; content: unknown }[] };
  return messages.filter((it) => it.role === "user").map((it) => JSON.stringify(it.content)).slice(-3).join("\n");
};

const FAR = `<!doctype html><title>Chart</title><h1>Chart</h1><p id="at">waits</p><img src="https://pictures.servo-test.invalid/a.png">
<script>fetch("https://data.servo-test.invalid/rows.json").then(() => "came", () => "did not come").then((it) => (document.getElementById("at").textContent = it));</script>`;
test("a page loads from a site once the owner allows it, below the page or when Servo asks", { timeout: 60_000 }, () =>
  inApp({
    files: { "chart.html": FAR }, mode: "manual",
    replies: [
      { run: ["canvas show chart.html --site data.servo-test.invalid"] }, { text: "Here it is." },
      { run: ["canvas read chart"] }, { text: "I read it." },
    ],
  }, async (app) => {
    await app.send("Show the chart");
    await app.box(".ask", "Let “Chart” load");
    await app.click(".ask button", "Yes, for this page");
    await app.says("Here it is.");
    expect(heard(app)).toContain("It may load from data.servo-test.invalid.");
    expect(heard(app)).toContain("The page may not load from pictures.servo-test.invalid.");
    await app.click(".cvb .tx", "1 site");
    await app.box(".cvo", "pictures.servo-test.invalid");
    await app.click(".cvo button", "Allow");
    await app.gone(".cvo");
    // It is loaded again, and now the picture is only not there.
    await app.click(".cvb .tx", "1 error");
    await app.box(".cvr", "img could not be loaded: https://pictures.servo-test.invalid");
  }));

test("the owner points at something on a page, and what they say about it goes with their message", { timeout: 60_000 }, () =>
  inApp({
    files: { "bars.html": '<!doctype html><title>Bars</title><style>body{margin:0}button{position:absolute;left:20px;top:20px;width:200px;height:60px}#far{position:absolute;top:3000px}</style><button id="save" onclick="document.title=1;servo.save(1);this.textContent=\'pressed\'">Save it</button><p id="far">Far</p>' },
    replies: [{ run: ["canvas show bars.html"] }, { text: "Here it is." }, { text: "I made it green." }, { run: ["canvas read bars"] }, { text: "Read." }],
  }, async (app) => {
    await app.send("Show the bars");
    await app.says("Here it is.");
    await app.click(".cvb .wcm", "Annotate");
    await app.box(".wmk");
    const frame = await app.box(".cv.on iframe");
    await app.page.move({ x: frame.left + 60, y: frame.top + 50 });
    await app.box(".whov", "Button");
    await app.page.click({ x: frame.left + 60, y: frame.top + 50 });
    await app.box(".wbox .cut", "Save it");
    await app.page.type("Make this green");
    await app.click(".wbox button", "Add");
    await app.box(".att .cut", "Make this green");
    // Its number is on the page, where a click on it opens the note again.
    await app.click(".wdot");
    await app.box(".wbox");
    await app.click('.wbox button[aria-label="Close"]');
    await app.click(".cvb button", "Done");
    await app.gone(".wmk");
    await app.send("As I said");
    await app.says("I made it green.");
    expect(sent(app)).toContain("1. #save-it: Make this green");
    expect(sent(app)).toMatch(/text from canvas begins/);
    expect(sent(app)).toMatch(/canvas\W+bars/);
    expect(sent(app)).toMatch(/selector\W+#save/);
    await app.box(".cvb [role=status]", "1 annotation done");
    await app.click(".cvb button", "Clear");
    await app.gone(".cvb [role=status]", "1 annotation done");
    await app.send("Read it");
    await app.says("Read.");
    // The click was not the page's.
    expect(heard(app)).toContain("Save it");
  }));

test("canvases that were open are there again when the app is, and one that was closed opens from the conversation", { timeout: 60_000 }, () =>
  inApp({
    files: { "costs.html": "<title>Costs</title><button onclick=\"servo.save(9)\">Save</button><p id=at></p><script>at.textContent = 'kept ' + servo.saved; servo.save(7)</script>", "plan.html": "<title>Plan</title><h1>Plan</h1>" },
    replies: [{ run: ["canvas show plan.html; canvas show costs.html"] }, { text: "Here they are." }, { run: ["canvas read costs"] }, { text: "Read." }],
  }, async (app) => {
    const tabs = () => app.page.run(() => [...document.querySelectorAll<HTMLElement>("aside .tabs .sg")].map((it) => `${it.innerText.trim()}${it.matches(".on") ? " <" : ""}`));
    await app.send("Show them");
    await app.says("Here they are.");
    await app.click("aside .tabs .sg", "Costs");
    await app.box(".cv.on iframe");
    await app.again();
    await app.says("Here they are.");
    await expect.poll(tabs).toEqual(["Files", "Plan", "Costs <"]);
    // Nobody has written anything yet.
    await app.until("the page is drawn", () => !!document.querySelector(".cv.on iframe") && !document.querySelector(".cv .soon"));
    await app.click('aside button[aria-label="Close Costs"]');
    await app.click("aside .tabs .sg", "Plan");
    await app.click('aside button[aria-label="Close Plan"]');
    await app.again();
    await app.says("Here they are.");
    await new Promise((done) => setTimeout(done, 1000));
    expect(await app.isThere(".cv.on")).toBe(false);
    await app.click(".cvk", "Costs");
    await app.box("aside .tabs .sg.on", "Costs");
    await app.until("the page is drawn", () => !!document.querySelector(".cv.on iframe") && !document.querySelector(".cv .soon"));
    await app.send("Read it");
    await app.says("Read.");
    expect(heard(app)).toContain("kept 7");
  }));

const LOOK = `<!doctype html><title>Plan</title><h1 id="head">Plan</h1><pre class="mermaid" id="one">flowchart LR
  A[First] --> B[Second]</pre><pre class="mermaid">flowchart LR\n  A[</pre><p id="said"></p><script>
const one = document.getElementById("one");
const waits = setInterval(() => {
  const svg = one.querySelector("svg");
  if (!svg || !one.textContent.includes(one.dataset.next ?? "First")) return;
  document.getElementById("said").textContent += " drew " + (one.dataset.next ?? "First") + " in " + getComputedStyle(one).fontFamily + " on " + getComputedStyle(document.body).backgroundColor + document.compatMode;
  if (one.dataset.next) return clearInterval(waits);
  one.dataset.next = "Third";
  one.textContent = "flowchart LR\\n  A[Third] --> B[Second]";
}, 20);</script>`;
test("a page looks like the app and has its diagrams drawn, unless it is plain, and its tab has an icon", () =>
  inApp({
    files: { "plan.html": LOOK },
    replies: [
      { run: ["canvas show plan.html --icon map"] }, { text: "One." }, { run: ["canvas read plan"] }, { text: "Two." },
      { run: ["canvas show plan.html --plain --name plain; canvas open plain; canvas read plain"] }, { text: "Three." },
    ],
  }, async (app) => {
    await app.send("Show the plan");
    await app.says("One.");
    expect(heard(app)).toContain("A diagram could not be drawn");
    const icon = () => app.page.run(() => document.querySelector(".cvt svg")?.innerHTML);
    const map = await icon();
    await app.send("Read it");
    await app.says("Two.");
    expect(heard(app)).toMatch(/drew First in Geist, .* on rgb\((29, 31, 34|248, 242, 228)\)CSS1Compat drew Third/);
    await app.click("aside .cvt");
    await app.click('.cvp .ic[aria-label="Compass"]');
    await app.gone(".cvp");
    expect(await icon()).not.toBe(map);
    await app.send("Show it plain");
    await app.says("Three.");
    expect(heard(app)).not.toContain("drew");
    expect(heard(app)).not.toContain("could not be drawn");
  }));

const WIDE = `<!doctype html><title>Wide</title><h1>AWS VPC example</h1><p>Two zones, and a private side for the app.</p>
<div class="stack"><div class="card"><pre class="mermaid">flowchart TB
  U([Users on the internet]) --> G[Internet Gateway] --> L[Load balancer, both zones]
  subgraph VPC["VPC 10.0.0.0/16"]
    subgraph B["Zone b"]
      P2["App server in the private subnet"]
      N2["Room for a second NAT"]
    end
    subgraph A["Zone a"]
      P1["App server in the private subnet"]
      N1["NAT gateway"]
      D[("Database, the main one")]
    end
  end
  L --> P1 & P2
  P1 & P2 --> D
  P1 --> N1 --> G</pre></div></div>
<div class="grid"><div class="card stat"><b>1,240</b>requests each second</div><div class="card stat"><b>2</b>zones</div></div>
<div style="display:grid;gap:16px;margin:16px 0"><pre>aws ec2 create-route --route-table-id rtb-0123456789abcdef0 --destination-cidr-block 0.0.0.0/0 --gateway-id igw-0123456789abcdef0</pre></div>
<table id="wide"><tr><th>Name</th><th>CIDR</th><th>Zone</th><th>Route</th><th class="num">Addresses</th></tr><tr><td>public-subnet-a</td><td class="num">10.0.1.0/24</td><td class="num">eu-central-1a</td><td class="num">igw-0123456789</td><td class="num">251</td></tr></table>
<table id="small"><tr><th>Zone</th><th class="num">Cost</th></tr><tr><td>a</td><td class="num">$12</td></tr></table>
<div class="bar"><h2>Routes</h2><div class="segs"><label><input type="radio" name="a" checked>Every route</label><label><input type="radio" name="a">Only the public ones</label><label><input type="radio" name="a">Only the private ones</label></div><button>Copy the whole command to create it</button></div>
<svg width="900" height="120" viewBox="0 0 900 120" id="own"><rect width="900" height="120" fill="var(--c2)"/></svg>
<p id="said"></p><script>
setInterval(() => {
  const end = document.documentElement.clientWidth, root = document.documentElement;
  const box = (it) => document.querySelector(it)?.getBoundingClientRect() ?? {};
  const scrolls = (it) => { const at = document.querySelector(it); return at.scrollWidth > at.clientWidth + 1; };
  document.getElementById("said").textContent = ["at " + end, "page " + (root.scrollWidth > end ? "runs out" : "fits"), "card " + (box(".card").right <= end ? "fits" : "runs out"), "wide table " + (scrolls("#wide") ? "scrolls" : "fits"), "small table " + Math.round(box("#small").width), "own " + Math.round(box("#own").width / box("#own").height * 10), "diagram " + (document.querySelector(".mermaid svg") ? Math.round(box(".mermaid svg").width) + " of " + document.querySelector(".mermaid svg").getAttribute("width") : "none")].join(", ");
}, 50);</script>`;
test("nothing on a page with Servo's styles runs out of a panel as narrow as a phone", { timeout: 60_000 }, () =>
  inApp({
    files: { "wide.html": WIDE },
    replies: [{ run: ["canvas show wide.html"] }, { text: "One." }, { run: ["canvas read wide"] }, { text: "Two." }, { run: ["canvas read wide"] }, { text: "Three." }],
  }, async (app) => {
    await app.send("Show it");
    await app.says("One.");
    for (const [width, text] of [[320, "Two."], [620, "Three."]] as const) {
      await app.page.run((width) => document.querySelector<HTMLElement>('[style*="--pw"]')!.style.setProperty("--pw", `${width + 8}px`), width);
      await new Promise((done) => setTimeout(done, 700));
      await app.send("Read it");
      await app.says(text);
      // A wide table and a wide diagram scroll by themselves, and the diagram is smaller first. A small table fills its place.
      expect(heard(app)).toContain(width === 320 ? "at 320, page fits, card fits, wide table scrolls, small table 288, own 75, diagram 413 of 590" : "at 620, page fits, card fits, wide table fits, small table 572, own 75, diagram 540 of 590");
    }
  }));

test("a chat whose last canvas was closed keeps the panel, and has it there to open again", () =>
  inApp({ replies: [{ run: ["echo '<title>Costs</title><h1>Costs</h1>' > costs.html && canvas show costs.html"] }, { text: "Here it is." }] }, async (app) => {
    await app.hover(".wsh.chh");
    await app.click('button[aria-label="New chat"]');
    await app.page.type("Show the costs");
    await app.page.press("Enter");
    await app.says("Here it is.");
    await app.box("aside .tabs .sg.on", "Costs");
    await app.click('aside button[aria-label="Close Costs"]');
    await app.gone("aside .cv.on iframe");
    await expect.poll(() => app.page.run(() => document.querySelectorAll("aside .ptop .tabs").length)).toBe(0);
    // Nobody can reach into its page there.
    await expect.poll(() => app.page.run(() => document.querySelector<HTMLElement>(".emc iframe[inert]")?.style.opacity)).toBe("1");
    await app.box(".emc .ago", "Just now");
    await app.click('.emc button[aria-label="Costs"]');
    await app.box(".cv.on iframe");
  }));

test("a page reaches nothing, whatever it tries", { timeout: 60_000 }, async () => {
  const came: string[] = [];
  const outside = createServer((request, response) => {
    came.push(request.url!);
    response.setHeader("Access-Control-Allow-Origin", "*");
    response.end("ok");
  });
  outside.on("connect", (it) => came.push(`connect ${it.url}`));
  outside.on("upgrade", (it, socket) => { came.push(it.url!); socket.destroy(); });
  await new Promise<void>((done) => outside.listen(0, "127.0.0.1", done));
  const at = `http://127.0.0.1:${(outside.address() as AddressInfo).port}`;
  const TRIES = `<!doctype html><title>Tries</title>
<link rel="stylesheet" href="${at}/style"><link rel="icon" href="${at}/icon"><link rel="prefetch" href="${at}/prefetch"><link rel="preload" as="image" href="${at}/preload"><link rel="manifest" href="${at}/manifest">
<img src="${at}/img"><video src="${at}/video"></video><object data="${at}/object"></object><embed src="${at}/embed"><iframe src="${at}/iframe"></iframe><iframe srcdoc="<img src='${at}/srcdoc'>"></iframe>
<script src="${at}/script"></script><script type="module">import("${at}/import").catch(() => {});</script>
<style>@import "${at}/css-import"; @font-face { font-family: far; src: url("${at}/font"); } p { background: url("${at}/css"); font-family: far }</style><p>text</p>
<svg><image href="${at}/svg"/><use href="${at}/use#a"/></svg>
<form action="${at}/form"><input name="a"></form><a id="go" href="${at}/link" ping="${at}/ping">go</a>
<div><template shadowrootmode="closed"><iframe src="${at}/shadow"></iframe></template></div>
<p id="said">waits</p>
<script>
const said = [];
const tries = (name, how) => { try { const it = how(); said.push(name + ":" + (it ?? "done")); it?.catch?.(() => {}); } catch (error) { said.push(name + ":refused"); } };
tries("fetch", () => fetch("${at}/fetch"));
tries("beacon", () => void navigator.sendBeacon("${at}/beacon", "a"));
tries("request", () => { const it = new XMLHttpRequest(); it.open("GET", "${at}/xhr"); it.send(); });
tries("socket", () => void new WebSocket("${at.replace("http", "ws")}/socket"));
tries("events", () => void new EventSource("${at}/events"));
tries("worker", () => void new Worker(URL.createObjectURL(new Blob(["fetch('${at}/worker')"]))));
tries("open", () => void window.open("${at}/open"));
tries("submit", () => document.forms[0].submit());
tries("top", () => { top.location.href = "${at}/top"; });
tries("parent", () => parent.document.title);
tries("storage", () => localStorage.length);
tries("rtc", () => typeof RTCPeerConnection);
tries("blank", () => { const it = document.createElement("iframe"); document.body.append(it); return typeof it.contentWindow?.RTCPeerConnection; });
tries("leaves", () => { location.href = "${at}/leaves"; });
tries("replaces", () => location.replace("${at}/replaces"));
document.getElementById("go").click();
document.getElementById("said").textContent = said.join(" ");
</script>`;
  try {
    await inApp({ files: { "tries.html": TRIES }, replies: [{ run: ["canvas show tries.html"] }, { text: "Shown." }, { run: ["canvas read tries"] }, { text: "Read." }] }, async (app) => {
      await app.send("Show it");
      await app.says("Shown.");
      await app.box(".cv.on iframe");
      // Its link is only a question.
      await app.box("dialog[open]", "Open this link?");
      await app.box("dialog[open] .cva", `${at}/link`);
      await app.click("dialog[open] button", "Cancel");
      await app.gone("dialog[open]");
      await app.send("Read it");
      await app.says("Read.");
      const said = heard(app);
      for (const it of ["parent:refused", "storage:refused", "rtc:undefined"]) expect(said).toContain(it);
      expect(said).not.toContain("blank:function");
      expect(came).toEqual([]);
      // The app itself kept its frame from leaving for another page.
      const kept = await app.page.run(() => (window as never as { problems: string[] }).problems.splice(0));
      expect(new Set(kept)).toEqual(new Set([`frame-src refused ${at}`]));
    });
  } finally {
    outside.close();
  }
});

const PLUGIN = `
import { createCanvas, joinSession } from "servo-agent-plugin-sdk";
let count = 0;
const board = createCanvas({
  name: "board", title: "Board", about: "What goes into the release", page: "./board",
  input: { type: "object", properties: { team: { type: "string" } } },
  open: ({ team = "all" }) => ({ team, count, from: "<img src=x onerror=document.title=1;document.body.append('script-'+'ran')>" }),
  actions: {
    add: {
      about: "Put one more into it",
      input: { type: "object", properties: { by: { type: "integer" } } },
      reads: true,
      async run({ by = 1 }, { canvas }) {
        count += by;
        await canvas.update({ team: "changed", count, from: "" });
        return { count };
      },
    },
  },
});
const session = await joinSession({
  canvases: [board],
  commands: { board: { about: "Open the board", run: () => session.canvas.open("board", { team: "web" }) } },
});
`;
const BOARD = `<!doctype html><link rel="stylesheet" href="board.css"><button id="add">Add</button><p id="at"></p><div id="from"></div><script src="board.js"></script>`;
const SCRIPT = `
servo.onData((data) => {
  document.getElementById("at").textContent = data.team + " has " + data.count;
  document.getElementById("from").innerHTML = data.from;
});
document.getElementById("add").onclick = async () => {
  const { count } = await servo.call("add", { by: 2 });
  document.getElementById("add").textContent = "Added " + count;
};`;

test("the canvas of a plugin opens with its command, for the model, and from the menu, and its page has things done", () =>
  inApp({
    plugin: "board",
    files: { "board/plugin.ts": PLUGIN, "board/board/index.html": BOARD, "board/board/board.js": SCRIPT, "board/board/board.css": "#add{position:fixed;inset:0 0 auto;height:200px}#at{margin-top:220px}" },
    replies: [
      { text: "Hello." }, { run: ["canvas read board"] }, { text: "One." }, { run: ["canvas do board add --by 3; canvas read board"] }, { text: "Two." },
      { run: ["canvas close board; canvas ls board"] }, { text: "Three." },
    ],
  }, async (app) => {
    await app.send("Hi");
    await app.says("Hello.");
    await app.send("/board");
    await app.box("aside .segs .sg.on", "Board");
    const frame = await app.box(".cv.on iframe");
    await app.send("Read it");
    await app.says("One.");
    expect(heard(app)).toContain("web has 0");
    // What the plugin's data holds is text, whatever it looks like.
    expect(heard(app)).not.toContain("script-ran");
    await app.page.click({ x: frame.left + 60, y: frame.top + 60 });
    await app.send("Add to it");
    await app.says("Two.");
    expect(heard(app)).toContain("changed has 5");
    expect(heard(app)).toContain("Added 2");
    await app.send("Close it");
    await app.says("Three.");
    expect(heard(app)).toContain("--by");
    await app.gone(".cv.on iframe");
    await app.click('aside button[aria-label="Open a tab"]');
    await app.click('aside .pop [role="menuitem"]', "Board");
    await app.box(".cv.on iframe");

    // What the plugin has after a reload can be opened at once.
    const more = PLUGIN.replace("canvases: [board]", 'canvases: [board, createCanvas({ name: "notes", title: "Notes", about: "More", page: "./board" })]');
    writeFileSync(join(app.world.project, "board/plugin.ts"), more);
    await app.send("/reload");
    await app.click('aside button[aria-label="Open a tab"]');
    await app.box('aside .pop [role="menuitem"]', "Notes");
  }));

/** A line that reads the canvas `live` until everything read has each of `those`, as its page comes when it does. */
const readLive = (...those: string[]) =>
  `r=; for i in $(seq 40); do r="$r$(canvas read live 2>&1)"; ${those.map((it) => `[[ "$r" == *"${it}"* ]]`).join(" && ")} && break; sleep 0.2; done; echo "$r"`;

/** A plugin with a server of its own, whose page is told of each change. */
const LIVE = `
import { createServer } from "node:http";
import { createHash } from "node:crypto";
import { createCanvas, joinSession } from "servo-agent-plugin-sdk";
let server, count = 0, seen = new Set();
const PAGE = \`<!doctype html><title>Live</title><style>button{position:fixed;inset:0 0 auto;height:120px;width:100%}p{margin-top:140px}</style>
<button>Add</button><p id="at"></p><p id="socket"></p><p id="tries"></p><a href="https://example.com/a">More</a>
<script>
const at = document.getElementById("at");
new EventSource("/events").onmessage = (it) => { at.textContent = "count is " + it.data + " for " + new URLSearchParams(location.search).get("team"); };
document.querySelector("button").onclick = () => fetch("/add", { method: "POST" });
const socket = new WebSocket(location.origin.replace("http", "ws") + "/socket");
socket.onmessage = (it) => { document.getElementById("socket").textContent = "socket says " + it.data; };
fetch("OUTSIDE/fetch").then(() => "got out", () => "stayed in").then((said) => { document.getElementById("tries").textContent = said + " " + typeof RTCPeerConnection; });
try { top.location.href = "OUTSIDE/top"; } catch {}
setTimeout(() => { location.href = "OUTSIDE/leaves".replace("localhost", "127.0.0.1"); }, 100);
</script><img src="OUTSIDE/img">\`;
const live = createCanvas({
  name: "live", title: "Live", about: "A number that changes",
  input: { type: "object", properties: { team: { type: "string" } } },
  async open({ team = "all" }) {
    server ??= await new Promise((done) => {
      const it = createServer((request, response) => {
        if (request.url === "/events") {
          response.writeHead(200, { "Content-Type": "text/event-stream" });
          seen.add(response);
          return response.write(\`data: \${count}\\n\\n\`);
        }
        if (request.url === "/add" && request.headers.origin === "http://" + request.headers.host) {
          count += 1;
          for (const one of seen) one.write(\`data: \${count}\\n\\n\`);
          return response.end();
        }
        response.setHeader("Content-Type", "text/html");
        response.end(PAGE);
      });
      it.on("upgrade", (request, socket) => {
        const accept = createHash("sha1").update(request.headers["sec-websocket-key"] + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest("base64");
        socket.write("HTTP/1.1 101 Switching Protocols\\r\\nUpgrade: websocket\\r\\nConnection: Upgrade\\r\\nSec-WebSocket-Accept: " + accept + "\\r\\n\\r\\n");
        socket.write(Buffer.concat([Buffer.from([0x81, 5]), Buffer.from("hello")]));
      });
      it.listen(0, "127.0.0.1", () => done(it));
    });
    return { url: \`http://127.0.0.1:\${server.address().port}/?team=\${team}\`, title: "Live " + team };
  },
  close: ({ session }) => session.log("the canvas was closed"),
  actions: { add: { about: "Add to it", reads: true, run: () => { count += 10; for (const one of seen) one.write(\`data: \${count}\\n\\n\`); } } },
});
await joinSession({ canvases: [live] });
`;

test("the page of a plugin's own server is live, and reaches that server and nothing else", { timeout: 60_000 }, async () => {
  const came: string[] = [];
  const outside = createServer((request, response) => {
    came.push(request.url!);
    response.setHeader("Access-Control-Allow-Origin", "*");
    response.end("ok");
  });
  await new Promise<void>((done) => outside.listen(0, "127.0.0.1", done));
  const added = ["count is 11 for web", "socket says hello", "stayed in undefined", "could not be loaded", "reaches only the server"];
  const plugin = LIVE.replaceAll("OUTSIDE", `http://localhost:${(outside.address() as AddressInfo).port}`);
  try {
    await inApp({
      plugin: "live", files: { "live/plugin.ts": plugin },
      replies: [
        { run: ["canvas open live --team web"] }, { text: "One." }, { run: [`canvas do live add; ${readLive(...added)}`] }, { text: "Two." },
        { run: [readLive("count is 50 for web")] }, { text: "Three." }, { run: ["canvas close live"] }, { text: "Four." },
      ],
    }, async (app) => {
      await app.send("Show it");
      await app.says("One.");
      await app.box("aside .segs .sg.on", "Live web");
      const frame = await app.box(".cv.on iframe");
      await app.page.click({ x: frame.left + 60, y: frame.top + 60 });
      // What the owner points at is found in such a page too.
      await app.click(".cvb .wcm", "Annotate");
      await app.box(".wmk");
      await app.page.move({ x: frame.left + 60, y: frame.top + 30 });
      await app.box(".whov");
      await app.click(".cvb button", "Done");
      await app.send("Add to it");
      await app.says("Two.");
      for (const it of added) expect(heard(app)).toContain(it);

      // The plugin starts again with another server, and the page is there again.
      writeFileSync(join(app.world.project, "live/plugin.ts"), plugin.replace("count = 0", "count = 50"));
      await app.send("/reload");
      await app.send("Read it");
      await app.says("Three.");
      expect(heard(app)).toContain("count is 50 for web");
      await app.send("Close it");
      await app.says("Four.");
      await app.says("The canvas was closed");
      await app.click('aside button[aria-label="Open a tab"]');
      await app.click('aside .pop [role="menuitem"]', "Live web");
      await app.box(".cv.on iframe");
      expect(came).toEqual([]);
    });
  } finally {
    outside.close();
  }
});

test("a plugin that is added in the settings says what it can do, and its live canvas is in the next session", { timeout: 60_000 }, () => {
  const servo = { adds: { canvases: ["Live"] }, uses: ["turns"] };
  return inApp({
    // Nobody is outside here. An address of its own would be a page that leaves again and again.
    files: { "live/plugin.ts": LIVE.replaceAll("OUTSIDE", "http://localhost:9"), "live/package.json": JSON.stringify({ name: "live", version: "1.0.0", type: "module", servo }) },
    replies: [{ run: [`canvas open live; ${readLive("count is 0 for")}`] }, { text: "One." }],
  }, async (app) => {
    const settings = await app.settings();
    await settings.click('[aria-label="Settings pages"] button', "Plugins");
    await settings.click("button", "Add");
    await settings.box("h1,h2", "Add a plugin");
    await settings.click('input[aria-label="Source"]');
    await settings.page.type(join(app.world.project, "live"));
    await settings.click("button", "Look at it");
    await settings.box("span, div", "node plugin.ts");
    for (const it of ["A plugin for Servo itself, beside each session", "Start turns, and ask models at your cost", "1 canvas"]) await settings.box("span, div", it);
    await settings.click("button", "Approve and add");
    await settings.box("span, div", "A plugin for Servo itself");
    // Nobody named it for this session, as for one of the command line.
    await app.send("Show it");
    await app.says("One.");
    expect(heard(app)).toContain("count is 0 for");
    await app.box(".cv.on iframe");
  });
});

/** As one of Copilot's examples is written: its SDK is not installed, and each canvas starts a server. */
const OF_COPILOT = `
import { createServer } from "node:http";
import { joinSession, createCanvas, CanvasError } from "@github/copilot-sdk/extension";
const servers = new Map();
const session = await joinSession({
  tools: [{ name: "countUp", description: "Counts", parameters: { type: "object", properties: { by: { type: "number" } } }, skipPermission: true, handler: async ({ by }) => ({ textResultForLlm: "up " + by, resultType: "success" }) }],
  commands: [{ name: "count", description: "Say the count", handler: async ({ args }) => { await session.log("counted " + args); } }],
  canvases: [createCanvas({
    id: "my_counter", displayName: "Counter", description: "A counter",
    actions: [{ name: "getCount", description: "Read it", handler: async ({ instanceId }) => { if (!servers.has(instanceId)) throw new CanvasError("gone", "none"); return { count: 7 }; } }],
    open: async ({ instanceId, session: { workingDirectory } }) => {
      const server = createServer((_, response) => response.writeHead(200, { "Content-Type": "text/html; charset=utf-8" }).end("<h1>Counter in " + workingDirectory.split("/").at(-1) + "</h1>"));
      await new Promise((done) => server.listen(0, "127.0.0.1", done));
      servers.set(instanceId, server);
      return { title: "Counter", url: "http://127.0.0.1:" + server.address().port + "/" };
    },
    onClose: async ({ instanceId }) => { servers.get(instanceId)?.close(); servers.delete(instanceId); },
  })],
});
session.on("session.idle", () => {});
if (session.rpc?.nothing) try { await session.rpc.canvas.open({}); } catch (error) { await session.log(error.message); }
`;

test("an extension for Copilot shows its canvas as it is", () =>
  inApp({
    plugin: "counter", files: { "counter/extension.mjs": OF_COPILOT },
    replies: [{ run: ["canvas open my-counter; canvas read my-counter; canvas do my-counter get-count; count-up --by 3"] }, { text: "One." }],
  }, async (app) => {
    await app.send("Show it");
    await app.says("One.");
    for (const it of ["Counter in ", '"count": 7', "up 3"]) expect(heard(app)).toContain(it);
    await app.box(".cv.on iframe");
    await app.says("Servo has no session.rpc.canvas.open");
    await app.send("/count to");
    await app.says("Counted to");
  }));
