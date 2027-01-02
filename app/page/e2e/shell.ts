import { createReadStream, existsSync, readFileSync, statSync, writeFileSync } from "node:fs";
import { type ChildProcess, spawn } from "node:child_process";
import { createServer, type Server, type ServerResponse } from "node:http";
import type { AddressInfo } from "node:net";
import { extname, join, normalize } from "node:path";
import { createInterface } from "node:readline";
import type { StoreFile } from "../src/model/host";
import type { Brought } from "../src/model/quick";
import type { Look } from "../src/model/look";
import type { NodeHost } from "../test/world";

const PAGE = new URL("../dist/", import.meta.url).pathname;
const SCENES = new URL("../dist-scenes/", import.meta.url).pathname;
const CONFIG = new URL("../../shell/tauri.conf.json", import.meta.url);
/** The policy that the shell gives with each script of the page, for its workers. */
const ofScripts = () => readFileSync(new URL("../../shell/script-policy.txt", import.meta.url), "utf8").trim();
/** The policy of the worker that draws Graphviz. */
const ofGraphs = () => readFileSync(new URL("../../shell/graph-policy.txt", import.meta.url), "utf8").trim();
/** The policy of the frame that canvases are shown in. */
const ofFrames = () => readFileSync(new URL("../../shell/frame-policy.txt", import.meta.url), "utf8").trim();
/** The policy of a view, for the sites that the query names. */
const ofViews = (query: string) => {
  const given = new URLSearchParams(query);
  const sites = (name: string) => (given.get(name) ?? "").split(",").filter(Boolean).join(" ");
  return readFileSync(new URL("../../shell/view-policy.txt", import.meta.url), "utf8").trim().replaceAll(" RESOURCES", ` ${sites("resources")}`).replace("CONNECT", sites("connect") || "'none'");
};
/** The policy around the page of a plugin's server, which the query names. */
const ofLive = (query: string) =>
  readFileSync(new URL("../../shell/live-policy.txt", import.meta.url), "utf8").trim().replace("PORT", new URLSearchParams(query).get("port")!);
const TERMINALS = new URL("../../shell/target/debug/terminals-for-tests", import.meta.url).pathname;
const TYPES: Record<string, string> = {
  ".css": "text/css", ".html": "text/html", ".js": "text/javascript", ".json": "application/json", ".ttf": "font/ttf",
  ".svg": "image/svg+xml",
};

/** The policy of the app, which may also reach this server, since that takes the place of Tauri's own calls. */
function policy(): string {
  const { csp } = JSON.parse(readFileSync(CONFIG, "utf8")).app.security as { csp: Record<string, string> };
  return Object.entries({ ...csp, "connect-src": "'self'", "frame-src": "'self'" }).map(([name, from]) => `${name} ${from}`).join("; ");
}

/**
 * What Tauri puts into the page before its own scripts, with a server in place of the shell. It runs in the
 * browser, so it can use nothing from here. What goes wrong in the page is kept for the test to read.
 */
function inPage(platform: string, buttons: object | null) {
  if (buttons) Object.assign(window, { servoButtons: buttons });
  Object.defineProperty(navigator, "platform", { value: platform });
  const calls = new Map<number, (it: unknown) => void>();
  let last = 0;
  const problems: string[] = [];
  const said = (error: unknown) => (error instanceof Error ? `${error.message}\n${error.stack}` : String(error));
  window.addEventListener("error", (it) => {
    // WebKit's way to say that what was measured is drawn in the next frame.
    if (!it.message.startsWith("ResizeObserver loop")) problems.push(said(it.error ?? it.message));
  });
  window.addEventListener("unhandledrejection", (it) => problems.push(said(it.reason)));
  document.addEventListener("securitypolicyviolation", (it) => problems.push(`${it.violatedDirective} refused ${it.blockedURI}`));
  const { error } = console;
  console.error = (...all) => {
    problems.push(all.map(said).join(" "));
    error(...all);
  };
  new EventSource("/heard").onmessage = (it) => {
    const { id, message } = JSON.parse(it.data) as { id: number; message: { message?: unknown } };
    // Tauri gives a page bytes as they are.
    const { bytes } = (message?.message ?? {}) as { bytes?: string };
    if (bytes !== undefined) message.message = Uint8Array.from(atob(bytes), (one) => one.charCodeAt(0)).buffer;
    calls.get(id)?.(message);
  };
  Object.assign(window, {
    problems,
    isTauri: true,
    __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
    __TAURI_INTERNALS__: {
      convertFileSrc: (name: string) => `/${name || "frame.html"}`,
      metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main", windowLabel: "main" } },
      transformCallback: (heard: (it: unknown) => void) => {
        calls.set((last += 1), heard);
        return last;
      },
      unregisterCallback: (id: number) => calls.delete(id),
      invoke: async (name: string, args: object) => {
        const answer = await fetch("/invoke", { method: "POST", body: JSON.stringify({ name, args }) });
        const it = (await answer.json()) as { is?: unknown; refused?: string };
        if (it.refused !== undefined) throw it.refused;
        return it.is ?? null;
      },
    },
  });
}

/** Answer with a file of `folder`. */
function give(folder: string, path: string, response: ServerResponse, query = "") {
  const file = join(folder, normalize(path));
  if (!existsSync(file) || !statSync(file).isFile()) return void response.writeHead(404).end();
  response.setHeader("Content-Type", TYPES[extname(file)] ?? "application/octet-stream");
  response.setHeader("Content-Security-Policy", path === "/frame.html" && !query ? ofFrames() : path === "/live.html" ? ofLive(query) : path === "/view.html" || path === "/frame.html" ? ofViews(query) : path.startsWith("/assets/graph-worker-") ? ofGraphs() : ofScripts());
  createReadStream(file).pipe(response);
}

async function listens(server: Server): Promise<string> {
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  return `http://127.0.0.1:${(server.address() as AddressInfo).port}/`;
}

/** A browser without pages for the scenes, which says yes to all that its developer protocol is asked. It runs in the browser too. */
function noPages() {
  // `&linux` in the address shows a scene as the Linux app has it.
  Object.defineProperty(navigator, "platform", { value: new URLSearchParams(location.search).has("linux") ? "Linux x86_64" : "MacIntel" });
  let heard: (told: object) => void = () => {};
  const pixel = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";
  const box = { x: 0, y: 0, width: 600, height: 700, clientWidth: 600, clientHeight: 700, pageX: 0, pageY: 0 };
  const answers: Record<string, object> = {
    "Page.getFrameTree": { frameTree: { frame: { id: "f", url: "about:blank", loaderId: "l", securityOrigin: "" } } },
    "Page.getNavigationHistory": { currentIndex: 0, entries: [{ id: 1, url: "about:blank" }] },
    "Page.getLayoutMetrics": { cssVisualViewport: box, cssLayoutViewport: box, cssContentSize: box },
    "Page.navigate": { frameId: "f", loaderId: "m" },
    "DOMSnapshot.captureSnapshot": { documents: [], strings: [] },
    "Accessibility.getFullAXTree": { nodes: [] },
    "Page.captureScreenshot": { data: pixel },
    "Runtime.evaluate": { result: { type: "undefined" } },
    "Runtime.callFunctionOn": { result: { type: "undefined" } },
  };
  Object.assign(window, {
    chromium: {
      nears: () => {},
      start: async (_: object, hears: typeof heard) => void (heard = hears),
      open: async ({ tab }: { tab: string }) => {
        heard({ opened: { tab } });
        // A file that the page gives by itself.
        Object.assign(window, { gives: () => heard({ gives: { tab, id: 2, name: "price-list.pdf", address: "http://localhost:5173/price-list.pdf", size: 48e6 } }) });
      },
      send: (tab: string, all: string[]) => {
        for (const one of all) {
          const { id, method, params } = JSON.parse(one) as { id: number; method: string; params?: { url?: string } };
          const says = (message: object) => queueMicrotask(() => heard({ said: { tab, message: JSON.stringify(message) } }));
          if (method === "Page.navigate" && params!.url!.endsWith(".zip")) {
            says({ method: "Page.downloadWillBegin", params: { frameId: "f", guid: "g", url: params!.url, suggestedFilename: "invoices-2026.zip" } });
            queueMicrotask(() => heard({ gives: { tab, id: 1, name: "invoices-2026.zip", address: params!.url, size: 48e6 } }));
            says({ id, result: { frameId: "f", errorText: "net::ERR_ABORTED" } });
            continue;
          }
          if (method === "Page.navigate") {
            const frame = { id: "f", loaderId: "m", url: params!.url, securityOrigin: "", mimeType: "text/html" };
            says({ method: "Page.frameNavigated", params: { frame, type: "Navigation" } });
            says({ method: "Page.loadEventFired", params: { timestamp: 0 } });
          }
          says({ id, result: answers[method] ?? {} });
        }
      },
      /** Half of the file comes by itself, and the rest once the test calls `comes`. */
      take: (tab: string, id: number, isTaken: boolean) => {
        const writes = (got: number, is: string) => heard({ writes: { tab, id, got, size: 48e6, is, file: "d1" } });
        if (!isTaken) return writes(0, "stopped");
        writes(12e6, "loading");
        Object.assign(window, { comes: () => writes(48e6, "done"), breaks: () => writes(12e6, "stopped") });
      },
      /** Where the page is drawn, over the app. */
      place: (_: string, place: object) => Object.assign(window, { places: [...((window as never as { places?: object[] }).places ?? []), place] }), close: () => {},
    },
  });
}

/** The page with the scenes of the design in place of a Servo, which `npm run build:scenes` makes. */
export async function scenes(): Promise<{ url: string; close: () => void }> {
  if (!existsSync(join(SCENES, "index.html"))) throw new Error("The scenes are not built. Run `npm run build:scenes` in app/page.");
  const server = createServer((request, response) => {
    const { pathname } = new URL(request.url!, "http://page");
    if (pathname === "/chromium.js") return response.writeHead(200, { "content-type": "text/javascript" }).end(`(${noPages})()`);
    if (pathname !== "/") return give(SCENES, pathname, response);
    const page = readFileSync(join(SCENES, "index.html"), "utf8").replace("<head>", '<head><script src="/chromium.js"></script>');
    response.writeHead(200, { "content-type": "text/html" }).end(page);
  });
  return { url: await listens(server), close: () => { server.closeAllConnections(); server.close(); } };
}

/** What the Tauri shell does for the page, for one that a browser shows. */
export class Shell {
  /** What the page asked the system for, such as `open_link https://getservo.dev`. */
  readonly asked: string[] = [];
  look: Look = { lights: "monotone", theme: "system" };
  /** The system that the page finds itself on. The tests run on Linux, and most are about the Mac app. */
  platform = "MacIntel";
  /** The window's buttons that the page has to draw, which makes it the one of Linux. */
  buttons: { left: string[]; right: string[] } | null = null;
  /** The windows of the app, which all hear of a change of its look. */
  windows: Shell[] = [this];
  /** What the item in the menu bar shows. */
  bar = "";
  /** Whether the page had its window appear. */
  isSeen = false;
  /** The page that the settings were opened on, while somebody sees their window. */
  settings: string | null = "";
  /** How long each answer of Servo takes to get here, in milliseconds, as on a busy computer. */
  slow = 0;
  /** What the owner picks in a dialog of the system. */
  chosen: string | null = null;
  files: string[] = [];
  /** The folders that wait for the page, as from `servo app`. */
  opened: string[] = [];
  private readonly server: Server;
  private readonly listens = new Map<string, number[]>();
  /** The line to the page. What is said before there is one waits. */
  private line: ServerResponse | null = null;
  private waits: string[] = [];
  private index = 0;
  /** The program that has the terminals, as the app does, and what hears each of them. */
  private terminals: ChildProcess | null = null;
  /** What they showed, one part after the other, and the size that the page gave the last one. */
  readonly printed: string[] = [];
  /** What their bash reads as it begins. */
  profile = `PS1='$ '\n`;
  size: { columns: number; rows: number } | null = null;
  private readonly hearing = new Map<string, (it: object) => void>();

  constructor(private readonly host: NodeHost) {
    const csp = policy();
    this.server = createServer(async (request, response) => {
      const { pathname, search } = new URL(request.url!, "http://page");
      if (pathname === "/heard") {
        response.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-store" });
        response.write(this.waits.splice(0).join("") || ":\n\n");
        this.line = response;
        return;
      }
      if (pathname === "/invoke") {
        const parts: Buffer[] = [];
        try {
          for await (const it of request) parts.push(it as Buffer);
        } catch (error) {
          // A page that is left or closed while it asks sends only a part, and nobody waits for the answer.
          if (request.aborted) return;
          throw error;
        }
        const { name, args } = JSON.parse(String(Buffer.concat(parts)));
        response.setHeader("Content-Type", "application/json");
        try {
          response.end(JSON.stringify({ is: await this.invoke(name, args) }));
        } catch (error) {
          response.end(JSON.stringify({ refused: String(error instanceof Error ? error.message : error) }));
        }
        return;
      }
      if (pathname === "/shell.js") {
        response.setHeader("Content-Type", "text/javascript");
        response.end(`(${inPage})(${JSON.stringify(this.platform)}, ${JSON.stringify(this.buttons)});`);
        return;
      }
      if (pathname === "/worker.js") {
        // Loads what it is told, and says whether it came. It has the policy of each script of the app.
        response.writeHead(200, { "Content-Type": "text/javascript", "Content-Security-Policy": ofScripts() });
        response.end('onmessage = ({ data }) => import(data).then(() => postMessage("loaded"), () => postMessage("refused"));');
        return;
      }
      if (pathname === "/") {
        // The page that listened is gone, and the new one counts from the start.
        this.listens.clear();
        response.writeHead(200, { "Content-Type": "text/html", "Content-Security-Policy": csp });
        response.end(readFileSync(join(PAGE, "index.html"), "utf8").replace("<head>", '<head><script src="/shell.js"></script>'));
        return;
      }
      give(PAGE, pathname, response, search);
    });
  }

  async open(): Promise<string> {
    if (!existsSync(join(PAGE, "index.html"))) throw new Error("The page is not built. Run `npm run build` in app/page.");
    return listens(this.server);
  }
  close() {
    this.terminals?.stdin?.end();
    this.server.closeAllConnections();
    this.server.close();
  }

  private say(id: number, message: unknown) {
    const line = `data: ${JSON.stringify({ id, message })}\n\n`;
    if (this.line) this.line.write(line);
    else this.waits.push(line);
  }
  /** Tell the window something, as the shell does when the owner picks a menu item. */
  emit(event: string, payload: unknown) {
    for (const id of this.listens.get(event) ?? []) this.say(id, { event, id, payload });
  }
  /** Pick an item of the menu bar, which has the shortcuts that macOS takes before the page. */
  menu(name: string) {
    this.emit("picked", name);
  }

  /** Open a folder in the app that runs, as `servo app` does. */
  opens(folder: string) {
    this.opened.push(folder);
    this.menu("opened");
  }

  /** Open the window of the settings, or close it with `null`, which leaves its page there. */
  shows(page: string | null) {
    this.settings = page;
    this.emit("opens", page);
  }

  /** Bring something from another app, as its right-click menu does. */
  brings(it: Brought) {
    this.brought = it;
    this.emit("brought", null);
  }
  private brought: Brought | null = null;
  /** Keep what this window says to the main one until `lets`. */
  holds = false;
  private readonly held: unknown[] = [];
  lets() {
    this.holds = false;
    for (const said of this.held.splice(0)) this.windows[0]!.emit("told", said);
  }

  private prefers(change: object) {
    this.look = Object.fromEntries(Object.entries({ ...this.look, ...change }).filter(([, it]) => it !== null)) as unknown as Look;
    for (const it of this.windows) {
      it.look = this.look;
      it.emit("look", this.look);
    }
  }
  /** Keep a shortcut for the quick window, unless it is one of macOS. */
  private takes(quick: string | null): string | null {
    if (quick === "Cmd+Space") return "system";
    this.prefers({ quick });
    return null;
  }

  private terminal(...call: (string | number)[]) {
    if (!this.terminals) {
      if (!existsSync(TERMINALS)) throw new Error("The terminals are not built. Run `cargo build -p servo-agent-app-terminals` in app/shell.");
      // The system's own prompt has the computer's name in it, and with a long one a test's command takes two rows.
      writeFileSync(join(this.host.env.HOME!, ".bash_profile"), this.profile);
      this.terminals = spawn(TERMINALS, { env: { ...this.host.env, BASH_SILENCE_DEPRECATION_WARNING: "1" }, stdio: ["pipe", "pipe", "inherit"] });
      createInterface({ input: this.terminals.stdout! }).on("line", (line) => {
        const [id, what, given = ""] = line.split("\t");
        const heard = this.hearing.get(id!);
        if (what === "shows") this.printed.push(Buffer.from(given, "hex").toString());
        if (what === "shows") heard?.({ bytes: Buffer.from(given, "hex").toString("base64") });
        else if (what === "runs") heard?.({ runs: given || null });
        else if (what === "over") heard?.({ over: true });
        else throw new Error(given);
      });
    }
    this.terminals.stdin!.write(`${call.join("\t")}\n`);
  }

  private async invoke(name: string, args: any): Promise<unknown> {
    const { host } = this;
    switch (name) {
      case "plugin:event|listen": {
        this.listens.set(args.event, [...(this.listens.get(args.event) ?? []), args.handler]);
        return args.handler;
      }
      case "plugin:event|unlisten": {
        this.listens.set(args.event, (this.listens.get(args.event) ?? []).filter((it) => it !== args.eventId));
        return;
      }
      case "start": {
        const id = Number(String(args.heard).split(":")[1]);
        this.index = 0;
        const tell = (message: object) => this.say(id, { index: this.index++, message });
        await host.start((lines) => (this.slow ? void setTimeout(tell, this.slow, { lines }) : tell({ lines })), (over) => tell({ over }));
        return true;
      }
      case "terminal_shell": return "bash";
      case "terminal_open": {
        const id = Number(String(args.heard).split(":")[1]);
        let index = 0;
        this.size = { columns: args.columns, rows: args.rows };
        this.hearing.set(String(args.id), (message) => this.say(id, { index: index++, message }));
        return this.terminal("open", args.id, args.columns, args.rows, "/bin/bash", args.folder, join(host.folder, "marks"));
      }
      case "terminal_write": return this.terminal("write", args.id, Buffer.from(args.text).toString("hex"));
      case "terminal_resize":
        this.size = { columns: args.columns, rows: args.rows };
        return this.terminal("resize", args.id, args.columns, args.rows);
      case "terminal_taken": case "terminal_close": return this.terminal(name.slice("terminal_".length), args.id);
      case "send": return host.send(args.line);
      case "close": return host.close();
      case "end": return host.kill();
      case "read": return host.read(args.name as StoreFile);
      case "write": return host.write(args.name as StoreFile, args.text);
      case "choose_folder": case "choose_save": return this.chosen;
      case "saved": return args.out;
      case "choose_files": return this.files;
      case "opened": return this.opened.splice(0);
      case "brought": {
        const { brought } = this;
        this.brought = null;
        return brought;
      }
      case "copied_files": return [];
      case "look": return this.look;
      case "prefer": return this.prefers(args.change);
      case "fonts": return { text: ["Helvetica"], code: ["Menlo"] };
      case "apps": return ["Zed", "Terminal"].map((name) => ({ path: `/Applications/${name}.app`, name, icon: [] }));
      case "choose_app": return null;
      case "pass_on": {
        if (this.holds) return void this.held.push(args.said);
        const [main, ...others] = this.windows;
        for (const it of this === main ? others : [main!]) it.emit("told", args.said);
        return;
      }
      case "menu_bar": return void (this.bar = `${args.needs || ""}${args.isWorking ? " working" : ""}`.trim());
      // The panel is a window of its own, which the main one has open too.
      case "quick_open": return (this.windows.at(-1) ?? this).emit("opens", "quick");
      case "quick_key": return this.takes(args.key);
      case "quick_records": case "browser_nears": return;
      // It goes to the main window, as a choice of the menu does.
      case "write_message": return this.windows[0]!.emit("picked", `write ${args.text}`);
      // The page is drawn, so the window can show itself.
      case "drawn": return void (this.isSeen = true);
      case "settings_opened": return this.settings;
      case "open_link": case "open_in": case "reach_canvas": case "reach_sites": case "drag": case "reveal": case "edit": case "open_settings": case "settings_changed": case "quit": case "show": case "quick_hide": case "window_press": case "close_window":
        this.asked.push([name, ...Object.values(args ?? {})].join(" "));
        return;
      default: throw new Error(`The shell has no ${name}`);
    }
  }
}
