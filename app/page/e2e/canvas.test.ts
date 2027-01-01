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
    await app.box(".cve", "1 error");

    await app.click('aside button[aria-label="Close Costs"]');
    await app.gone(".cv.on iframe");
    await app.click('aside button[aria-label="Open a tab"]');
    await app.click('aside .pop [role="menuitem"]', "Costs");
    await app.box(".cv.on iframe");
  }));

test("a chat whose last canvas was closed has no strip of tabs", () =>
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
