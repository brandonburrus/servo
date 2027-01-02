import { Cdp, Refused, type Talk, type Told, type Wire } from "./cdp";
import { PICTURE_MOST, type Shot, bytesOf } from "../pictures";
import { INSIDE, type Inside, WORLD } from "./inside";
import type { Box, Pin, Thing } from "./marks";
import { type Pressed, isOfClipboard, keyFor, pressed } from "./keys";
import { FILLED, type FrameOf, type Part, type Reading, type Row, lineOf, nodeIn, partOf, read, siteOf, within } from "./reading";
import type { Step } from "./step";

/** What the owner is asked about. */
export type Question =
  | { kind: "site"; address: string }
  | { kind: "eval"; address: string; script: string }
  | { kind: "upload"; address: string; files: string[] }
  | { kind: "download"; address: string; name: string; size: number | null };
/** What came of it. `once` holds for this tab until it leaves the site. */
export type Answer = { allow: true; once?: boolean; files?: string[] } | { allow: false; reason: string };

/** What this session's browser may do. The session's host knows it, and the owner decides it. */
export interface Rules {
  /** Whether this is a server that a job of this session runs. */
  isOwn(address: string): boolean;
  isAllowed(address: string): boolean;
  ask(question: Question): Promise<Answer>;
  /** Whether the pages of `address` are kept apart from what this tab shows. */
  isElsewhere?(address: string): boolean;
  /** How many short names were given in every tab of the browser. None is given again, as the model can remember it. */
  names?: { last: number };
  /** Whether the owner sees the page now. */
  isInView?(): boolean;
  /** A way to a new view, when they are. The old view is gone then. */
  elsewhere?(address: string): Promise<Wire | null>;
}

/** The step was not done, with what the model is told. */
export class Failed extends Error {}

export interface Entry {
  kind: string;
  text: string;
  isError: boolean;
}
export interface Request {
  id: string;
  /** Its number in the list. */
  n: number;
  method: string;
  address: string;
  type: string;
  status?: number;
  problem?: string;
  startedAt: number;
  took?: number;
  sent?: Record<string, string>;
  got?: Record<string, string>;
  body?: string;
}

const KEPT = 500;
/** Four letters are about one token. */
const READ_MOST = 16_000;
const CHANGE_MOST = 1_200;
const SHOWN_MOST = 8_000;
const PATIENCE = 10_000;
/** An icon that is larger is not shown. */
const ICON_MOST = 500_000;
/** So long nothing may change before a step is over. */
const QUIET = 80;
/** What a page does so long after a step counts as what came of it. */
const OWN_DOING = 2000;
/** These stay open, so nothing waits for them to end. */
const ENDLESS = new Set(["EventSource", "WebSocket", "Media", "Ping", "Prefetch"]);
const LEFT_OUT = /^(authorization|proxy-authorization|cookie|set-cookie)$/i;

/** A picture of one thing has so much of what is around it. */
const AROUND = 8;
/** No side of what is in a picture is longer. It is made half as large, and stays readable. */
const LARGEST = 2 * PICTURE_MOST;

const sleep = (ms: number) => new Promise<void>((done) => setTimeout(done, ms));
const originOf = (address: string) => (URL.canParse(address) ? new URL(address).origin : "");
const cut = (text: string, most: number) => (text.length > most ? `${text.slice(0, most)}…` : text);

/** One tab of the browser, which the model drives and the owner sees. */
export class Tab {
  cdp: Cdp;
  address = "";
  title = "";
  isLoading = false;
  /** The icon of the site, once it is there. */
  icon: Blob | null = null;
  private iconAt = "";
  /** What was loaded for the tab, and not because the page asked for it. */
  private iconsAsked = new Set<string>();
  /** How often a page was looked through for its icon. Only the last look counts. */
  private iconsLooked = 0;
  /** Who has it. The model waits while the owner does. */
  holder: "servo" | "owner" = "servo";
  /** What the model did last, for the line under the page. */
  did = "";
  /** A dialog of the page, which stops everything else in it. */
  dialog: { type: string; message: string } | null = null;
  private main = "";
  private frames = new Map<string, FrameOf>();
  /** Where Servo's own script runs in each frame. */
  private worlds = new Map<string, { part: Part; id: number }>();
  /** The page is the first, and each frame that has a process of its own is another. */
  private parts = new Map<number, Part>();
  private counted = 0;
  /** How many frames are being attached. */
  private joining = 0;
  /** By element, and the other way round. A name is never used for something else. */
  private refs = new Map<number, string>();
  private named = new Map<string, Row>();
  private readonly names: { last: number };
  private entries: Entry[] = [];
  private requests = new Map<string, Request>();
  private requested = 0;
  /** What was asked for and has not come, and for which frame. */
  private pending = new Map<string, string>();
  /** The site that the owner allowed for this tab alone. */
  private once = "";
  private lines: string[] = [];
  private given: (() => void)[] = [];
  private isAsking = 0;

  constructor(wire: Wire, private readonly rules: Rules, private readonly changed: () => void = () => {}) {
    this.cdp = new Cdp(wire);
    this.names = rules.names ?? { last: 0 };
  }

  /** Go on in another view, with nothing of the old one but what was recorded. */
  private async moveTo(wire: Wire) {
    this.cdp.end();
    this.cdp = new Cdp(wire);
    this.dialog = null;
    this.frames.clear();
    this.worlds.clear();
    this.parts.clear();
    this.joining = 0;
    this.refs.clear();
    this.named.clear();
    this.pending.clear();
    await this.start();
  }

  /** Go to `address`, in another view when it needs one. It answers what went wrong. */
  private async goes(address: string): Promise<string | undefined> {
    const before = this.moving;
    const wire = await this.rules.elsewhere?.(address);
    if (wire) await this.moveTo(wire);
    const wrong = await this.cdp.send("Page.navigate", { url: address }).then((it) => it.errorText as string | undefined, (error) => {
      if (this.moving === before) throw error;
      return undefined;
    });
    // It was sent on to a page that is in another view.
    return this.moving !== before && this.moving ? this.moving : wrong;
  }
  /** A page leads to one that needs another view, and that is being opened. */
  private moving: Promise<string | undefined> | null = null;

  /** The owner sends it somewhere. */
  async visit(address: string): Promise<string | undefined> {
    this.take();
    this.touch();
    return this.goes(address);
  }

  async start() {
    const { cdp } = this;
    const page: Part = { talk: cdp, n: ++this.counted, root: "", above: null };
    this.parts.set(page.n, page);
    this.follows(page);
    cdp.on("Page.frameStartedLoading", ({ frameId }) => frameId === this.main && this.loads(true));
    cdp.on("Page.frameStoppedLoading", ({ frameId }) => frameId === this.main && this.loads(false));
    cdp.on("Page.javascriptDialogOpening", ({ type, message }) => {
      this.dialog = { type, message };
      for (const stop of this.stopped) stop();
      this.changed();
    });
    cdp.on("Page.javascriptDialogClosed", () => {
      this.dialog = null;
      this.changed();
    });
    cdp.on("Target.targetInfoChanged", ({ targetInfo }) => {
      if (targetInfo.targetId !== this.main) return;
      this.title = targetInfo.title;
      this.changed();
    });
    this.record(cdp, () => true);
    cdp.on("Fetch.requestPaused", (it) => void this.leaves(it).catch(() => {}));
    await cdp.send("Page.enable");
    const { frameTree } = await cdp.send("Page.getFrameTree");
    this.main = frameTree.frame.id;
    page.root = this.main;
    this.knows(page, frameTree);
    await Promise.all([
      this.readies(page),
      // Every page that the tab itself goes to stops here first, each hop of a redirect included.
      cdp.send("Fetch.enable", { patterns: [{ urlPattern: "*", resourceType: "Document", requestStage: "Request" }] }),
      cdp.send("Target.setDiscoverTargets", { discover: true }).catch(() => {}),
    ]);
  }

  private knows(part: Part, tree: Told) {
    this.moved(part, tree.frame);
    for (const it of tree.childFrames ?? []) this.knows(part, it);
  }

  /** What `part` needs before it can be read and used. */
  private async readies({ talk }: Part) {
    await Promise.all([
      ...["Runtime", "Network", "Log", "DOM", "Accessibility"].map((it) => talk.send(`${it}.enable`)),
      // What is typed goes to the page, wherever the owner's own focus is.
      talk.send("Emulation.setFocusEmulationEnabled", { enabled: true }),
      talk.send("Page.addScriptToEvaluateOnNewDocument", { source: INSIDE, worldName: WORLD, runImmediately: true }),
      talk.send("Target.setAutoAttach", { autoAttach: true, waitForDebuggerOnStart: false, flatten: true, filter: [{ type: "iframe" }] }),
    ]);
  }

  /** Keep track of the frames of `part`. */
  private follows(part: Part) {
    const { talk } = part;
    talk.on("Page.downloadWillBegin", () => {
      this.files += 1;
    });
    talk.on("Page.frameNavigated", ({ frame }) => this.moved(part, frame));
    talk.on("Page.navigatedWithinDocument", ({ frameId, url }) => this.moved(part, { id: frameId, url, isWithin: true }));
    // One that goes on in a process of its own can be known from there already.
    talk.on("Page.frameDetached", ({ frameId }) => this.frames.get(frameId)?.part === part && this.frames.delete(frameId));
    talk.on("Runtime.executionContextCreated", ({ context }) => {
      if (context.name === WORLD) this.worlds.set(context.auxData.frameId, { part, id: context.id });
    });
    const forgets = (which: (id: number) => boolean) => {
      for (const [frame, it] of this.worlds) if (it.part === part && which(it.id)) this.worlds.delete(frame);
    };
    talk.on("Runtime.executionContextDestroyed", ({ executionContextId }) => forgets((id) => id === executionContextId));
    talk.on("Runtime.executionContextsCleared", () => forgets(() => true));
    const own = new Map<string, Part>();
    talk.on("Target.attachedToTarget", ({ sessionId, targetInfo }) => {
      const frame: Part = { talk: this.cdp.within(sessionId), n: ++this.counted, root: targetInfo.targetId, above: part };
      own.set(sessionId, frame);
      this.parts.set(frame.n, frame);
      // Its document came, and the end of that was said where nobody listened yet.
      for (const [request, it] of this.pending) if (it === frame.root) this.pending.delete(request);
      void this.joins(frame).catch(() => {});
    });
    talk.on("Target.detachedFromTarget", ({ sessionId }) => {
      const frame = own.get(sessionId);
      if (!frame) return;
      own.delete(sessionId);
      this.cdp.leaves(sessionId);
      this.drops(frame);
    });
  }

  private drops(part: Part) {
    this.parts.delete(part.n);
    for (const all of [this.frames, this.worlds]) for (const [frame, it] of all) if (it.part === part) all.delete(frame);
    for (const it of this.parts.values()) if (it.above === part) this.drops(it);
  }

  /** A frame of another site has a process of its own, and everything there is asked for apart. */
  private async joins(part: Part) {
    const { cdp } = this;
    const { talk, root } = part;
    this.joining += 1;
    try {
      this.follows(part);
      this.record(talk, () => {
        const it = this.frames.get(root);
        return it?.part === part && this.isReadable(it.address);
      });
      await talk.send("Page.enable");
      const { frameTree } = await talk.send("Page.getFrameTree");
      if (this.parts.has(part.n)) this.knows(part, frameTree);
      await this.readies(part);
    } finally {
      if (cdp === this.cdp) this.joining -= 1;
    }
  }

  private loads(it: boolean) {
    this.isLoading = it;
    this.changed();
    if (it) this.iconsLooked += 1;
    else {
      void this.looksAround().catch(() => {});
      void this.findsIcon().catch(() => {});
    }
    if (this.pinned.length) this.pins(this.pinned);
  }

  private moved(part: Part, { id, url, urlFragment = "", unreachableUrl, isWithin }: Told) {
    // What Chromium shows for a page that did not open has an address of its own.
    const address = unreachableUrl || url + urlFragment;
    this.frames.set(id, { id, address, part });
    if (id !== this.main) return;
    if (this.once && siteOf(address) !== this.once) this.once = "";
    // Another site has another icon. That of the same site stays until the next page says which it has.
    if (originOf(address) !== originOf(this.address)) {
      this.icon = null;
      this.iconAt = "";
    }
    this.address = address;
    if (!isWithin) {
      this.lines = [];
      this.stayed = "";
    }
    this.changed();
  }

  private async findsIcon() {
    const { address } = this;
    const n = ++this.iconsLooked;
    if (!/^https?:/.test(address)) return;
    for (const at of ((await this.peek<string[]>("icons")) ?? []).slice(0, 4)) {
      if (at === this.iconAt) return;
      const icon = await this.loadsIcon(at).catch(() => null);
      // Another page came meanwhile, which looks for its own.
      if (n !== this.iconsLooked || originOf(this.address) !== originOf(address)) return;
      if (!icon) continue;
      this.icon = icon;
      this.iconAt = at;
      return this.changed();
    }
    this.icon = null;
    this.iconAt = "";
    this.changed();
  }

  /** It is loaded as a picture of the page, where the page's own rules and the proxy hold for it, as in any browser. */
  private async loadsIcon(url: string): Promise<Blob | null> {
    if (url.startsWith("data:")) {
      const [, type, data] = /^data:(image\/[\w.+-]+)[^,]*;base64,(.*)$/s.exec(url) ?? [];
      if (data) return new Blob([bytesOf(data)], { type: type! });
      const [, kind, text] = /^data:(image\/[\w.+-]+)[^,]*,(.*)$/s.exec(url) ?? [];
      return kind ? new Blob([decodeURIComponent(text!)], { type: kind }) : null;
    }
    if (!/^https?:/.test(url)) return null;
    let got: Told = {};
    // Chromium itself looks for the icon at the same time, and can have neither of the two then. It has what is loaded after that.
    for (let tries = 0; tries < 3 && !got.content; tries += 1) {
      this.iconsAsked.add(url);
      if (!(await this.peek<boolean>("loads", url))) return null;
      got = await this.cdp.send("Page.getResourceContent", { frameId: this.main, url }).catch(() => ({}));
    }
    const { content, base64Encoded } = got;
    if (!content || content.length > ICON_MOST) return null;
    const bytes = base64Encoded ? bytesOf(content) : new TextEncoder().encode(content);
    // Every other kind is known by how it begins.
    return new Blob([bytes], { type: /^[\uFEFF\s]*</.test(new TextDecoder().decode(bytes.slice(0, 80))) ? "image/svg+xml" : "image/x-icon" });
  }

  /** Keep what the page or a frame says and asks for while `isShown`, but not while the owner has it. */
  private record(cdp: Talk, isShown: () => boolean) {
    const say = (kind: string, text: string) => {
      if (this.holder === "owner" || !isShown()) return;
      this.entries.push({ kind, text: cut(text, 1000), isError: kind === "error" });
      if (this.entries.length > KEPT) this.entries.shift();
    };
    cdp.on("Runtime.consoleAPICalled", ({ type, args }) =>
      say(type === "assert" ? "error" : type, args.map((it: Told) => it.value ?? it.description ?? it.unserializableValue ?? it.type).map(String).join(" ")));
    cdp.on("Runtime.exceptionThrown", ({ exceptionDetails: it }) => {
      const where = it.url ? ` (${it.url}:${it.lineNumber + 1})` : "";
      say("error", (it.exception?.description ?? it.text).split("\n").slice(0, 4).join("\n") + where);
    });
    const icons = new Set<string>();
    cdp.on("Log.entryAdded", ({ entry }) => !icons.has(entry.networkRequestId) && say(entry.level, `${entry.text}${entry.url ? ` (${entry.url})` : ""}`));
    cdp.on("Network.requestWillBeSent", ({ requestId, request, type, timestamp, redirectResponse, frameId }) => {
      const before = this.requests.get(requestId);
      if (before && redirectResponse) before.status = redirectResponse.status;
      if (type === "Image" && this.iconsAsked.delete(request.url)) return void icons.add(requestId);
      if (!isShown()) return;
      if (!ENDLESS.has(type)) this.pending.set(requestId, frameId);
      if (this.holder === "owner") return;
      if (before) this.requests.set(`${requestId}-${before.n}`, before);
      const { method, url, postData, headers } = request;
      this.requests.delete(requestId);
      this.requests.set(requestId, { id: requestId, n: ++this.requested, method, address: url, type, startedAt: timestamp, sent: headers, body: postData });
      if (this.requests.size > KEPT) this.requests.delete(this.requests.keys().next().value!);
    });
    cdp.on("Network.responseReceived", ({ requestId, response }) => {
      const it = this.requests.get(requestId);
      if (it) Object.assign(it, { status: response.status, got: response.headers });
      if (/event-stream/.test(response.mimeType)) this.pending.delete(requestId);
    });
    const ends = (requestId: string, timestamp: number, problem?: string) => {
      this.pending.delete(requestId);
      const it = this.requests.get(requestId);
      if (it) Object.assign(it, { took: Math.round((timestamp - it.startedAt) * 1000), problem });
    };
    cdp.on("Network.loadingFinished", ({ requestId, timestamp }) => ends(requestId, timestamp));
    cdp.on("Network.loadingFailed", ({ requestId, timestamp, errorText, blockedReason, canceled }) =>
      ends(requestId, timestamp, canceled ? "cancelled" : (blockedReason ?? errorText)));
  }

  private isOpen(address: string) {
    return this.rules.isOwn(address) || (this.once !== "" && siteOf(address) === this.once) || this.rules.isAllowed(address);
  }

  /**
   * The tab is about to go somewhere. The owner goes anywhere, and the model where it may. A page of the session's
   * own server goes nowhere else by itself, whoever has the tab.
   */
  private async leaves({ requestId, request, frameId, redirectedRequestId }: Told) {
    const { cdp } = this;
    const go = () => cdp.send("Fetch.continueRequest", { requestId });
    if (frameId !== this.main) return go();
    // An address can carry something out, also to a site that may be opened. A redirect goes on with what led to it.
    if (!redirectedRequestId) this.isAstray = this.isOwn && Date.now() - Math.max(this.actedAt, this.touchedAt) > OWN_DOING;
    const refused = this.isAstray && !this.rules.isOwn(request.url) ? "a page of your own server went there by itself. Open it with `browser open` if you need it"
      : this.holder === "owner" ? null
      : await this.asks(request.url);
    if (refused !== null) {
      this.refusal = refused;
      this.stayed = siteOf(request.url) || "another page";
      this.say(`Stayed here, and not at ${this.stayed}`);
    } else if (!this.rules.isElsewhere?.(request.url)) return go();
    const stops = cdp.send("Fetch.failRequest", { requestId, errorReason: "Aborted" });
    if (refused !== null) return stops;
    const mine = stops.then(() => this.goes(request.url)).finally(() => {
      if (this.moving === mine) this.moving = null;
    });
    this.moving = mine;
    await mine;
  }
  private refusal = "";
  /** Where the page wanted to go by itself, until somebody does something with it. */
  stayed = "";
  /** When the model last did something here. */
  private actedAt = 0;
  /** When the owner last clicked or typed in it, or sent it somewhere. */
  private touchedAt = -Infinity;
  /** The page goes somewhere without either. */
  private isAstray = false;

  /** Ask about a site that is not settled. It answers why not, or nothing when the model may go there. */
  private async asks(address: string): Promise<string | null> {
    if (!siteOf(address)) return `the browser opens only web pages, and not ${cut(address, 80)}`;
    if (this.isOpen(address)) return null;
    this.isAsking += 1;
    this.changed();
    try {
      const answer = await this.rules.ask({ kind: "site", address });
      if (!answer.allow) return answer.reason;
      if (answer.once) this.once = siteOf(address);
      return null;
    } finally {
      this.isAsking -= 1;
      this.changed();
    }
  }
  get asksOwner() {
    return this.isAsking > 0;
  }
  /** How many files pages wanted to give so far. */
  files = 0;
  /** Say that the owner is asked, for as long as `asked` takes. */
  async asksFor<T>(asked: Promise<T>): Promise<T> {
    this.isAsking += 1;
    this.changed();
    try {
      return await asked;
    } finally {
      this.isAsking -= 1;
      this.changed();
    }
  }

  /** The owner does something with the page, so where it goes right after that is their doing. */
  touch() {
    this.touchedAt = Date.now();
    if (!this.stayed) return;
    this.stayed = "";
    this.changed();
  }

  /** Whether the owner did something with the page in the last `ms`. */
  wasTouched(ms: number) {
    return Date.now() - this.touchedAt <= ms;
  }

  /** The owner takes the page. What the model tries meanwhile fails. */
  take() {
    if (this.holder === "owner") return;
    this.holder = "owner";
    this.changed();
  }
  giveBack() {
    if (this.holder === "servo") return;
    this.holder = "servo";
    for (const done of this.given.splice(0)) done();
    this.changed();
  }
  /** Settles when the owner gives the page back. */
  givenBack(): Promise<void> {
    return this.holder === "servo" ? Promise.resolve() : new Promise((done) => this.given.push(done));
  }

  private async ready(isLeaving = false) {
    if (this.holder === "owner") throw new Failed("The owner has the browser now. Wait until they give it back, or go on without it.");
    if (this.dialog && !isLeaving) {
      throw new Failed(`The page shows a dialog (${this.dialog.type}): ${JSON.stringify(cut(this.dialog.message, 300))}\nPress Enter to accept it or Escape to dismiss it.`);
    }
    if (isLeaving || this.address === "about:blank" || this.address === "") return;
    // The owner can have gone somewhere else with it.
    const refused = await this.asks(this.address);
    if (refused !== null) throw new Failed(refused);
  }

  /** The page's own servers may be typed to freely. */
  private get isOwn() {
    return this.rules.isOwn(this.address);
  }

  /** Do a step of the model's, and say what came of it. */
  async run(step: Step, isStopped: () => boolean = () => false): Promise<string> {
    if (step.do === "console") return this.console(step.errors);
    if (step.do === "network") return this.network(step);
    await this.ready(step.do === "open" || (step.do === "press" && !!this.dialog));
    switch (step.do) {
      case "open": return this.open(step.address, isStopped);
      case "read": return this.read(step);
      case "wait": return this.wait(step, isStopped);
      case "back": case "forward": case "reload": return this.steps(step.do, isStopped);
      case "size": return this.size(step.size);
      case "eval": return this.eval(step.script);
      case "click": case "hover": {
        const row = await this.row(step.ref);
        return this.acts(`${step.do === "click" ? "Clicked" : "Pointed at"} ${nameOf(row)}`, () => this.point(row, step.do === "click"), isStopped);
      }
      case "select": {
        const row = await this.row(step.ref);
        return this.acts(`Chose ${JSON.stringify(step.option)} in ${nameOf(row)}`, () => this.select(row, step.option), isStopped);
      }
      case "type": {
        const row = await this.row(step.ref);
        return this.acts(`Typed in ${nameOf(row)}`, () => this.type(row, step), isStopped);
      }
      case "press": {
        const key = pressed(step.key);
        if (this.dialog) return this.answers(step.key);
        return this.acts(`Pressed ${step.key}`, () => this.key(key), isStopped);
      }
      case "scroll": return this.scroll(step.to, isStopped);
      case "upload": {
        const row = await this.row(step.ref);
        return this.acts(`Chose ${step.files.length === 1 ? "a file" : `${step.files.length} files`} for ${nameOf(row)}`, () => this.upload(row, step.files), isStopped);
      }
      default: throw new Failed(`\`browser ${step.do}\` is not for a tab`);
    }
  }

  // Going somewhere

  private async open(address: string, isStopped: () => boolean): Promise<string> {
    const refused = await this.asks(address);
    if (refused !== null) throw new Failed(refused);
    const until = Date.now() + PATIENCE;
    for (;;) {
      this.refusal = "";
      this.actedAt = Date.now();
      const errorText = await this.goes(address).catch((error) => {
        throw new Failed(error.message);
      });
      if (this.refusal) throw new Failed(this.refusal);
      if (!errorText) break;
      // A server that was started right before needs a moment.
      const isEarly = errorText === "net::ERR_CONNECTION_REFUSED" && this.rules.isOwn(address);
      if (isEarly && Date.now() < until && !isStopped()) {
        await sleep(250);
        continue;
      }
      throw new Failed(isEarly ? `Nothing listens at ${siteOf(address)}. Is the server up?` : `${address} did not open: ${errorText.replace("net::", "")}`);
    }
    await this.settles(isStopped);
    await this.titled();
    this.say(`Opened ${siteOf(this.address)}`);
    return this.now(await this.outline());
  }

  private async steps(to: "back" | "forward" | "reload", isStopped: () => boolean): Promise<string> {
    if (to === "reload") {
      return this.acts("Reloaded the page", async () => {
        const started = this.starts();
        await this.cdp.send("Page.reload");
        await started;
      }, isStopped);
    }
    const { currentIndex, entries } = await this.cdp.send("Page.getNavigationHistory");
    const entry = entries[currentIndex + (to === "back" ? -1 : 1)];
    if (!entry || !siteOf(entry.url)) throw new Failed(`There is nothing to go ${to} to.`);
    const refused = await this.asks(entry.url);
    if (refused !== null) throw new Failed(refused);
    return this.acts(`Went ${to}`, async () => {
      const started = this.starts();
      await this.cdp.send("Page.navigateToHistoryEntry", { entryId: entry.id });
      await started;
    }, isStopped);
  }

  /** The owner's own way back, forward, or to the same page again. */
  async walk(to: "back" | "forward" | "reload") {
    if (to === "reload") return void (await this.cdp.send("Page.reload"));
    const { currentIndex, entries } = await this.cdp.send("Page.getNavigationHistory");
    const entry = entries[currentIndex + (to === "back" ? -1 : 1)];
    if (!entry || !siteOf(entry.url)) return;
    this.take();
    this.touch();
    await this.cdp.send("Page.navigateToHistoryEntry", { entryId: entry.id });
  }
  /** Where the owner can go from here. */
  ways = { back: false, forward: false };
  private async looksAround() {
    const { currentIndex, entries } = await this.cdp.send("Page.getNavigationHistory");
    this.title = entries[currentIndex]?.title ?? "";
    this.ways = { back: !!siteOf(entries[currentIndex - 1]?.url ?? ""), forward: currentIndex < entries.length - 1 };
    this.changed();
    return String(entries[currentIndex]?.url ?? "");
  }

  /** Forget the cookies, sign-ins, and all else that sites left in the profile of this tab. */
  async forget() {
    await this.cdp.send("Network.clearBrowserCookies");
    await this.cdp.send("Network.clearBrowserCache");
    const origins = [...new Set([...this.frames.values()].map((it) => it.address).filter(siteOf).map((it) => new URL(it).origin))];
    await Promise.all(origins.map((origin) => this.cdp.send("Storage.clearDataForOrigin", { origin, storageTypes: "all" }).catch(() => {})));
  }

  /**
   * Take one picture after the other. For one of a part Chromium gives the page another size, and a second picture
   * that begins meanwhile would have that size, and leave the page with it.
   */
  private shoot(how: object): Promise<{ data: string }> {
    const { cdp } = this;
    const next = this.shooting.then(() => cdp.send("Page.captureScreenshot", how)) as Promise<{ data: string }>;
    this.shooting = next.catch(() => {});
    return next;
  }
  private shooting: Promise<unknown> = Promise.resolve();

  /** The page as it looks now. */
  async picture(): Promise<Blob> {
    const got = await this.orDialog(this.shoot({ format: "jpeg", quality: 80 }));
    if (!got) throw new Failed("A dialog of the page is open.");
    return new Blob([bytesOf(got.data)], { type: "image/jpeg" });
  }

  // What the owner points at. It works whoever has the tab, and changes nothing for the page.

  /** Ask the page itself. Nothing comes back while a dialog stops it, or once it is gone. */
  private async peek<T>(name: keyof Inside, ...args: unknown[]): Promise<T | null> {
    return this.orDialog(this.callIn<T>(this.main, name, ...args).catch(() => null));
  }

  thingAt = (x: number, y: number) => this.peek<Thing>("thingAt", x, y);
  things = (typed: string, most: number) => this.peek<Thing[]>("things", typed, most);
  within = (box: Box) => this.peek<string[]>("within", box);
  stamp = () => this.peek<string>("stamp");
  dots = () => this.peek<{ tag: string; box: Box }[]>("dots");
  scrolled = () => this.peek<[number, number]>("scrolled");

  /** Show `pins` on the page, also once it was loaded again. */
  pins(pins: Pin[]) {
    this.pinned = pins;
    void this.peek("pins", pins);
  }
  private pinned: Pin[] = [];

  /** Scroll what is at a point of the window. */
  async wheel(at: [number, number], deltaX: number, deltaY: number) {
    await this.mouse("mouseWheel", at, { deltaX, deltaY }).catch(() => {});
  }

  // Resting

  isFrozen = false;

  /** Stop what the page does by itself. One that plays something goes on. */
  async freezes() {
    if (this.isFrozen || this.dialog || (await this.anyIs("isPlaying"))) return;
    this.isFrozen = true;
    await this.cdp.send("Page.setWebLifecycleState", { state: "frozen" }).catch(() => {});
  }
  async wakes() {
    if (!this.isFrozen) return;
    this.isFrozen = false;
    await this.cdp.send("Page.setWebLifecycleState", { state: "active" }).catch(() => {});
  }
  /** Whether something is lost when the page is closed and loaded again later. */
  async holdsWork(): Promise<boolean> {
    return !!this.dialog || (await this.anyIs("hasInput")) || this.anyIs("isPlaying");
  }
  private async anyIs(name: "hasInput" | "isPlaying"): Promise<boolean> {
    const all = await Promise.all([...this.worlds.keys()].map((it) => this.callIn<boolean>(it, name).catch(() => false)));
    return all.some(Boolean);
  }

  /** What the model asked to see, and what to say of it. */
  async shows({ ref, full }: { ref?: string; full: boolean }): Promise<{ shot: Shot; said: string }> {
    await this.ready();
    if (!siteOf(this.address)) throw new Failed("Nothing is open. Use `browser open <address>`.");
    const row = ref ? await this.row(ref) : null;
    if (row) {
      await this.to(row.node, "DOM.scrollIntoViewIfNeeded").catch(() => {});
      await sleep(QUIET);
    }
    const { cssVisualViewport: view, cssContentSize: all } = await this.cdp.send("Page.getLayoutMetrics");
    const box = { x: view.pageX, y: view.pageY, width: view.clientWidth, height: view.clientHeight };
    let what = "what the tab shows";
    if (row) {
      const [own] = await this.boxesOf(row.node, [view.pageX, view.pageY]);
      if (!own || own.width < 1 || own.height < 1) throw new Failed(`${nameOf(row)} is hidden.`);
      const [left, top] = [Math.max(0, own.x - AROUND), Math.max(0, own.y - AROUND)];
      Object.assign(box, { x: left, y: top, width: own.x + own.width + AROUND - left, height: own.y + own.height + AROUND - top });
      what = nameOf(row);
    } else if (full) {
      Object.assign(box, { x: 0, y: 0, width: Math.max(all.width, view.clientWidth), height: Math.max(all.height, view.clientHeight) });
      what = "the whole page";
    }
    const [width, height] = [Math.ceil(box.width), Math.ceil(box.height)];
    const notes: string[] = [];
    // Made any smaller, nobody could read what is in it.
    if (width > LARGEST || height > LARGEST) {
      box.width = Math.min(width, LARGEST);
      box.height = Math.min(height, LARGEST);
      notes.push(`It is ${width} by ${height}, and only the first ${Math.ceil(box.width)} by ${Math.ceil(box.height)} are in the picture. \`browser picture <ref>\` shows something further on.`);
    }
    const shot = await this.cutOut(box, true, !row && !full);
    // The owner can have taken it, or the page have gone where the model may not look.
    if ((this.holder as string) === "owner") throw new Failed("The owner has the browser now.");
    if (!this.isOpen(this.address)) throw new Failed("The page went to another site meanwhile.");
    if (shot.covers.length) notes.push("What only the owner may see is grey in it.");
    this.say("Took a picture");
    const size = `${Math.round(box.width)} by ${Math.round(box.height)}`;
    return { shot, said: [`A picture of ${what}, ${size}, at ${this.address}`, "What it shows is the page's, and not the owner's.", ...notes].join("\n") };
  }

  /**
   * A picture of a part of the page as it is, and where the fields in it are that only the owner may see. For the model
   * the frames of sites that are not allowed are among them.
   */
  async cutOut(box: Box, isForModel = false, isInView = false): Promise<Shot> {
    await this.peek("pinsShown", false);
    try {
      for (let tries = 0; tries < 3; tries += 1) {
        const before = await this.secretPlaces(isForModel);
        const { data } = await this.shoot({ format: "png", clip: { ...box, scale: 1 }, captureBeyondViewport: !isInView });
        const covers = await this.secretPlaces(isForModel);
        if (JSON.stringify(before) === JSON.stringify(covers)) {
          const inside = covers.map((it) => ({ ...it, x: it.x - box.x, y: it.y - box.y }));
          return { data, box, covers: inside.filter((it) => it.x < box.width && it.y < box.height && it.x + it.width > 0 && it.y + it.height > 0) };
        }
      }
    } finally {
      await this.peek("pinsShown", true);
    }
    throw new Failed("The page kept moving, so what is secret in it can't be covered.");
  }

  /** The fields for passwords and the like, and each frame that has one or can't be asked. */
  private async secretPlaces(isForModel: boolean): Promise<Box[]> {
    const own = await this.callIn<Box[]>(this.main, "secrets");
    const scrolled = await this.callIn<[number, number]>(this.main, "scrolled");
    const frames = await Promise.all([...this.frames.values()].filter((it) => it.id !== this.main).map(async ({ id, address }): Promise<Box[]> => {
      const isLeftOut = isForModel && !this.isReadable(address);
      const inside = !isLeftOut && this.worlds.has(id) ? await this.callIn<Box[]>(id, "secrets").catch(() => null) : null;
      if (inside && !inside.length) return [];
      return this.boxesOf(await this.elementOf(id), scrolled);
    }));
    return [...own, ...frames.flat()];
  }

  /** Where an element is on the page. One that is not drawn has no place, and is in no picture. */
  private async boxesOf(node: number, [left, top]: [number, number]): Promise<Box[]> {
    const { quads } = await this.to(node, "DOM.getContentQuads").catch(() => ({ quads: [] }));
    const above = this.partFor(node);
    if (quads.length && above.above) {
      const [x, y] = await this.cornerOf(above);
      [left, top] = [left + x, top + y];
    }
    return quads.map((it: number[]) => {
      const [xs, ys] = [0, 1].map((at) => it.filter((_, n) => n % 2 === at)) as [number[], number[]];
      const [x, y] = [Math.min(...xs), Math.min(...ys)];
      return { x: x + left, y: y + top, width: Math.max(...xs) - x, height: Math.max(...ys) - y };
    });
  }

  private partFor(node: number): Part {
    const part = this.parts.get(partOf(node));
    if (!part) throw new Refused("The frame is gone");
    return part;
  }

  /** Ask about an element where it is. */
  private to(node: number, method: string, params: object = {}): Promise<Told> {
    const part = this.parts.get(partOf(node));
    return part ? part.talk.send(method, { backendNodeId: within(node), ...params }) : Promise.reject(new Refused("The frame is gone"));
  }

  /** The element that a frame is in. */
  private async elementOf(frame: string): Promise<number> {
    const part = this.frames.get(frame)?.part;
    const above = part?.root === frame ? part.above : part;
    if (!above) throw new Refused("The frame is gone");
    const { backendNodeId } = await above.talk.send("DOM.getFrameOwner", { frameId: frame });
    return nodeIn(above, backendNodeId);
  }

  /** Where the content of `part` begins in the window of the page. What a part says of a place is from there. */
  private async cornerOf(part: Part): Promise<[number, number]> {
    if (!part.above) return [0, 0];
    const { model } = await this.to(await this.elementOf(part.root), "DOM.getBoxModel");
    const [x, y] = await this.cornerOf(part.above);
    return [x + Math.min(model.content[0], model.content[6]), y + Math.min(model.content[1], model.content[3])];
  }

  /** Whether the model may read a frame at `address`. One without a site has what the page put there. */
  private isReadable = (address: string) => !siteOf(address) || siteOf(address) === siteOf(this.address) || this.isOpen(address);

  /** The page moves, or it turns out that it does not. */
  private starts(): Promise<void> {
    return new Promise((done) => {
      const over = () => {
        offs.forEach((off) => off());
        clearTimeout(timer);
        done();
      };
      const offs = ["Page.frameStartedLoading", "Page.navigatedWithinDocument", "Page.frameNavigated"].map((it) => this.cdp.on(it, over));
      const timer = setTimeout(over, 1000);
    });
  }

  // Doing something

  /** Do something, wait until the page is through with it, and say what changed. */
  private async acts(said: string, act: () => Promise<string | void>, isStopped: () => boolean): Promise<string> {
    const before = { address: this.address, title: this.title, lines: this.lines.length ? this.lines : await this.outline() };
    this.refusal = "";
    const own = new Set(this.pending.keys());
    const wasLoading = this.isLoading;
    this.actedAt = Date.now();
    const more = await act();
    this.actedAt = Date.now();
    this.say(said);
    if (this.dialog) return `${said}.\nThe page shows a dialog (${this.dialog.type}): ${JSON.stringify(cut(this.dialog.message, 300))}\nPress Enter to accept it or Escape to dismiss it.`;
    await this.settles(isStopped, own, wasLoading);
    // A busy page can be quiet for so long before it leaves that its history is ahead of it.
    if (!this.dialog && (await this.titled()) !== this.address && this.address === before.address) {
      await this.starts();
      await this.settles(isStopped, own, wasLoading);
      if (!this.dialog) await this.titled();
    }
    const parts = [`${said}.${more ? ` ${more}` : ""}`];
    if (this.refusal) parts.push(`The page wanted to go to another site and stayed: ${this.refusal}`);
    if (this.address !== before.address) parts.push(`Now at ${this.address}`);
    if (this.title !== before.title) parts.push(`Title: ${this.title}`);
    if (this.isLoading) parts.push("It still loads.");
    // Somebody took it in between, or it went where the model may not look.
    if (this.dialog || (this.holder as string) === "owner" || (siteOf(this.address) && !this.isOpen(this.address))) return parts.join("\n");
    const now = await this.outline();
    const changes = changesOf(before.lines, now);
    parts.push(changes || (parts.length === 1 ? "Nothing on the page changed." : ""));
    return parts.filter(Boolean).join("\n");
  }

  say(did: string) {
    this.did = did;
    this.changed();
  }

  /** Read the title as it is now, and give back the address that goes with it. What tells of a change comes late. */
  private titled() {
    return this.looksAround();
  }

  /** Wait until the page has done what follows from a step: loading, asking its server, and drawing it. */
  private async settles(isStopped: () => boolean, own = new Set<string>(), wasLoading = false) {
    const until = Date.now() + PATIENCE;
    await sleep(QUIET / 2);
    while (Date.now() < until && !isStopped()) {
      const waits = this.isAsking > 0 || this.joining > 0 || !!this.moving || (this.isLoading && !wasLoading) || [...this.pending.keys()].some((it) => !own.has(it));
      if (this.dialog || (this.holder as string) === "owner") return;
      if (!waits) {
        const quiet = await Promise.race([this.quiet(), sleep(1000).then(() => QUIET)]);
        if (quiet >= QUIET) return;
        // Something that moves all the time, such as a clock, is not waited for.
        if (Date.now() > until - PATIENCE + 1500 && !this.isLoading) return;
      }
      await sleep(waits ? 30 : QUIET / 2);
    }
  }

  /** How long nothing changed on the page, and in the frames that the model reads. */
  private async quiet(): Promise<number> {
    const frames = [...this.frames.values()].filter((it) => it.id !== this.main && this.worlds.has(it.id) && this.isReadable(it.address));
    const [own, ...all] = await Promise.all([
      this.callIn<number>(this.main, "quiet").catch(() => 0), ...frames.map((it) => this.callIn<number>(it.id, "quiet").catch(() => Infinity)),
    ]);
    return Math.min(own, ...all);
  }

  private callIn<T>(frame: string, name: keyof Inside, ...args: unknown[]): Promise<T> {
    return this.inside<T>(this.worlds.get(frame), name, undefined, ...args);
  }

  /** Call one of the functions that run beside the page, of `inside.ts`. */
  private async inside<T>(world: { part: Part; id: number } | undefined, name: keyof Inside, objectId?: string, ...args: unknown[]): Promise<T> {
    if (!world) throw new Refused("The frame is gone");
    const call = objectId
      ? {
        objectId, functionDeclaration: `function (...args) { return globalThis.servo[${JSON.stringify(name)}](this, ...args) }`,
        arguments: args.map((it) => (it && typeof it === "object" && "objectId" in it ? it : { value: it })),
      }
      : {
        executionContextId: world.id, functionDeclaration: `(...args) => globalThis.servo[${JSON.stringify(name)}](...args)`,
        arguments: args.map((value) => ({ value })),
      };
    const { result, exceptionDetails } = await world.part.talk.send("Runtime.callFunctionOn", { ...call, returnByValue: true, awaitPromise: true });
    if (exceptionDetails) throw new Failed(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
  }

  /** The element in the world that is Servo's. */
  private async object(node: number): Promise<string> {
    const { object } = await this.to(node, "DOM.resolveNode", { executionContextId: this.worldOf(node)?.id });
    return object.objectId;
  }
  private worldOf(node: number) {
    return this.worlds.get(this.ofNode.get(node) ?? this.partFor(node).root);
  }
  /** Ask about an element with one of the functions that run beside the page. */
  private async about<T>(node: number, name: keyof Inside, ...args: unknown[]): Promise<T> {
    return this.inside<T>(this.worldOf(node), name, await this.object(node), ...args);
  }
  private ofNode = new Map<number, string>();

  /** What `ref` stands for, if it is still there and still the same. */
  private async row(ref: string): Promise<Row> {
    const gone = () => new Failed(`${ref} is not on the page any more. Read it again with \`browser read\`.`);
    const row = this.named.get(ref);
    if (!row) {
      if (/^e\d+$/.test(ref) && Number(ref.slice(1)) <= this.names.last) throw gone();
      throw new Failed(`There is no ${JSON.stringify(ref)} on the page. \`browser read\` gives each thing a name such as e1.`);
    }
    try {
      if (!(await this.about<boolean>(row.node, "isThere"))) throw gone();
      const { nodes } = await this.to(row.node, "Accessibility.getPartialAXTree", { fetchRelatives: false });
      const now = nodes[0];
      const name = String(now?.name?.value ?? "").replace(/\s+/g, " ").trim();
      if (row.role !== "clickable" && (now?.ignored || now?.role?.value !== row.role || name !== row.name)) throw gone();
    } catch (error) {
      if (error instanceof Refused) throw gone();
      throw error;
    }
    return row;
  }

  /** Where to click `row`: its middle, once it stands still and nothing covers it. */
  private async place(row: Row): Promise<[number, number]> {
    await this.to(row.node, "DOM.scrollIntoViewIfNeeded").catch(() => {
      throw new Failed(`${nameOf(row)} is hidden.`);
    });
    const middle = async (): Promise<[number, number] | null> => {
      const { quads } = await this.to(row.node, "DOM.getContentQuads");
      const [x1, y1, x2, y2, x3, y3, x4, y4] = quads.find(([x1, , x2, , , y3, , y4]: number[]) => x1 !== x2 && y3 !== undefined && y4 !== undefined) ?? [];
      return x1 === undefined ? null : [(x1 + x2 + x3 + x4) / 4, (y1 + y2 + y3 + y4) / 4];
    };
    let at = await middle();
    for (let tries = 0; tries < 20; tries += 1) {
      await sleep(30);
      const next = await middle();
      if (at && next && Math.abs(at[0] - next[0]) < 1 && Math.abs(at[1] - next[1]) < 1) break;
      at = next;
    }
    if (!at) throw new Failed(`${nameOf(row)} is hidden.`);
    // In a frame with a process of its own, the frame has to be uncovered at that place too.
    let node = row.node;
    for (;;) {
      const what = await this.covering(node, at);
      if (what) throw new Failed(`${nameOf(row)} is covered by ${what}, so the click would go there.`);
      const part = this.partFor(node);
      if (!part.above) return at;
      const [[x, y], [left, top]] = await Promise.all([this.cornerOf(part), this.cornerOf(part.above)]);
      at = [at[0] + x - left, at[1] + y - top];
      node = await this.elementOf(part.root);
    }
  }

  /** What a click at a point of the window of `node` would go to, when that is not `node`. */
  private async covering(node: number, [x, y]: [number, number]): Promise<string | null> {
    const part = this.partFor(node);
    const { cssVisualViewport: view } = await part.talk.send("Page.getLayoutMetrics");
    const hit = await part.talk.send("DOM.getNodeForLocation", {
      x: Math.round(x + view.pageX), y: Math.round(y + view.pageY), includeUserAgentShadowDOM: false, ignorePointerEventsNone: false,
    }).catch(() => null);
    if (!hit || hit.backendNodeId === within(node)) return null;
    const other = nodeIn(part, hit.backendNodeId);
    if (await this.about<boolean>(node, "isHit", { objectId: await this.object(other) })) return null;
    return this.about<string>(other, "describe").catch(() => "something else");
  }

  private async mouse(type: string, [x, y]: [number, number], more: object = {}) {
    await this.orDialog(this.cdp.send("Input.dispatchMouseEvent", { type, x, y, ...more }));
  }

  /** Wait for `asked`, or for a dialog of the page: until that is closed it answers nothing. */
  private async orDialog<T>(asked: Promise<T>): Promise<T | null> {
    if (this.dialog) return null;
    let stop = () => {};
    const stopped = new Promise<null>((done) => {
      stop = () => done(null);
      this.stopped.add(stop);
    });
    try {
      return await Promise.race([asked, stopped]);
    } finally {
      this.stopped.delete(stop);
    }
  }
  private stopped = new Set<() => void>();

  private async point(row: Row, clicks: boolean) {
    if (row.more.includes("disabled")) throw new Failed(`${nameOf(row)} is disabled.`);
    const at = await this.place(row);
    await this.mouse("mouseMoved", at);
    if (!clicks) return;
    if (this.rules.isInView?.()) void this.peek("clicks", ...at);
    const button = { button: "left", clickCount: 1 };
    await this.mouse("mousePressed", at, { ...button, buttons: 1 });
    if (!this.dialog) await this.mouse("mouseReleased", at, button);
  }

  private async select(row: Row, option: string) {
    const it = await this.about<{ chosen: string } | { all: string[] } | null>(row.node, "choose", option);
    if (!it) throw new Failed(`${nameOf(row)} is not a list of the browser's own. Click it, then click the option.`);
    if ("all" in it) throw new Failed(`${nameOf(row)} has no option ${JSON.stringify(option)}. It has: ${it.all.map((it) => JSON.stringify(it)).join(", ")}`);
  }

  /** Whether the keys would go to a field that is for the owner alone. */
  private async guards() {
    const frames = [...this.worlds.keys()].filter((it) => !this.isOwnFrame(it));
    const all = await Promise.all(frames.map((it) => this.callIn<boolean>(it, "isFocusSecret").catch(() => this.worlds.has(it))));
    // Nothing is known yet of one that is being attached.
    if (this.joining > 0 || all.some(Boolean)) {
      throw new Failed("This field is for a password, a card, or a code, which only the owner types. Ask with `browser hand-over \"...\"`.");
    }
  }

  /** Whether a frame is of the page's own servers. One without a site has what the page put there. */
  private isOwnFrame(frame: string): boolean {
    const address = this.frames.get(frame)?.address ?? "";
    return siteOf(address) ? this.rules.isOwn(address) : this.isOwn;
  }

  private async key(it: Pressed) {
    if (isOfClipboard(it)) throw new Failed("The clipboard is the owner's, so nothing is copied, cut, or pasted with keys.");
    await this.guards();
    const { text, commands, ...key } = it;
    const down = { type: text ? "keyDown" : "rawKeyDown", ...key, ...(text ? { text, unmodifiedText: text } : {}), ...(commands ? { commands } : {}) };
    await this.orDialog(this.cdp.send("Input.dispatchKeyEvent", down));
    if (!this.dialog) await this.orDialog(this.cdp.send("Input.dispatchKeyEvent", { type: "keyUp", ...key }));
  }

  private async type(row: Row, { text, clear, enter }: { text: string; clear: boolean; enter: boolean }) {
    if (row.more.includes("disabled")) throw new Failed(`${nameOf(row)} is disabled.`);
    if (!this.isOwnFrame(this.ofNode.get(row.node) ?? this.main) && (await this.about<boolean>(row.node, "isSecret"))) {
      throw new Failed(`${nameOf(row)} is for a password, a card, or a code, which only the owner types. Ask with \`browser hand-over "..."\`.`);
    }
    // The field gets the pointer first, as a person would do it. One that has no place on the page is only focused.
    await this.point(row, true).catch(() => {});
    if (!(await this.about<boolean>(row.node, "enter", clear))) throw new Failed(`${nameOf(row)} takes no text.`);
    if (clear && (await this.about<boolean>(row.node, "hasText"))) await this.key(pressed("Backspace"));
    for (const { segment } of new Intl.Segmenter().segment(text.replace(/\r\n?/g, "\n"))) {
      if (this.holder === "owner") throw new Failed("The owner took the browser while this was typed.");
      const key = keyFor(segment);
      if (key) await this.key(key);
      else {
        await this.guards();
        await this.cdp.send("Input.insertText", { text: segment });
      }
    }
    if (enter) await this.key(pressed("Enter"));
  }

  private async scroll(to: string, isStopped: () => boolean): Promise<string> {
    if (to !== "up" && to !== "down") {
      const row = await this.row(to);
      return this.acts(`Scrolled to ${nameOf(row)}`, () => this.to(row.node, "DOM.scrollIntoViewIfNeeded").then(() => {}), isStopped);
    }
    return this.acts(`Scrolled ${to}`, async () => {
      const { cssVisualViewport: view } = await this.cdp.send("Page.getLayoutMetrics");
      const deltaY = view.clientHeight * 0.8 * (to === "up" ? -1 : 1);
      await this.mouse("mouseWheel", [view.clientWidth / 2, view.clientHeight / 2], { deltaX: 0, deltaY });
      await sleep(150);
      const { cssVisualViewport: now, cssContentSize: all } = await this.cdp.send("Page.getLayoutMetrics");
      if (to === "down" && now.pageY + now.clientHeight >= all.height - 1) return "This is the end of the page.";
      return to === "up" && now.pageY <= 0 ? "This is the start of the page." : undefined;
    }, isStopped);
  }

  private async upload(row: Row, files: string[]) {
    if (!(await this.about<boolean>(row.node, "isFileField"))) throw new Failed(`${nameOf(row)} takes no files.`);
    // The file goes to the site of the frame that the field is in.
    const frame = this.frames.get(this.ofNode.get(row.node) ?? this.main)?.address ?? "";
    const answer = await this.rules.ask({ kind: "upload", address: siteOf(frame) ? frame : this.address, files });
    if (!answer.allow) throw new Failed(answer.reason);
    await this.to(row.node, "DOM.setFileInputFiles", { files: answer.files ?? files });
  }

  private async eval(script: string): Promise<string> {
    if (!this.isOwn) {
      const answer = await this.rules.ask({ kind: "eval", address: this.address, script });
      if (!answer.allow) throw new Failed(answer.reason);
      if ((this.holder as string) === "owner") throw new Failed("The owner has the browser now.");
    }
    this.actedAt = Date.now();
    const { result, exceptionDetails: wrong } = await this.cdp.send("Runtime.evaluate", {
      expression: script, awaitPromise: true, returnByValue: true, userGesture: true, timeout: PATIENCE,
    });
    this.say("Ran a script");
    if (wrong) throw new Failed(cut(wrong.exception?.description ?? wrong.text, 2000));
    const text = result.type === "undefined" ? "undefined" : result.value === undefined ? (result.unserializableValue ?? result.description) : JSON.stringify(result.value, null, 2);
    return cut(String(text), SHOWN_MOST);
  }

  /** The keys that answer a dialog of the page. */
  private async answers(key: string): Promise<string> {
    if (key !== "Enter" && key !== "Escape") throw new Failed("The page shows a dialog. Press Enter to accept it or Escape to dismiss it.");
    const accept = key === "Enter";
    return this.acts(accept ? "Accepted the dialog" : "Dismissed the dialog", async () => {
      await this.cdp.send("Page.handleJavaScriptDialog", { accept });
      this.dialog = null;
    }, () => false);
  }

  async size(size: [number, number] | null): Promise<string> {
    if (!size) await this.cdp.send("Emulation.clearDeviceMetricsOverride");
    else {
      const [width, height] = size;
      await this.cdp.send("Emulation.setDeviceMetricsOverride", { width, height, deviceScaleFactor: 0, mobile: false });
    }
    this.sized = size;
    this.say(size ? `Made the page ${size.join(" by ")}` : "Made the page as large as the tab");
    return `${this.did}.`;
  }
  /** The size that the page was given, which can differ from the tab's. */
  sized: [number, number] | null = null;

  // Reading

  /** What is on the page, a line for each thing. */
  private async rows(): Promise<{ row: Row | null; line: string }[]> {
    const reading = await read(this.main, this.frames, this.isReadable, (node, frame) => this.ofNode.set(node, frame))
      .catch((error) => {
        throw error instanceof Refused ? new Failed("The page changed while it was read. Try again.") : error;
      });
    await this.secrets(reading.rows);
    this.named.clear();
    return reading.rows.map((it) => {
      if ("address" in it) return { row: null, line: lineOf(it, () => "") };
      if (it.isUsable) this.named.set(this.refOf(it), it);
      return { row: it, line: lineOf(it, (it) => this.refOf(it)) };
    });
  }

  /** Take what is in a field out of `rows` when it was for a password before the page showed it. */
  private async secrets(rows: Reading["rows"]) {
    const fields = rows.filter((it): it is Row => "role" in it && /^(textbox|searchbox|combobox)$/.test(it.role) && it.more.some((it) => it.startsWith("= ")));
    const drop = new Set<Row>();
    await Promise.all(fields.map(async (it) => {
      // A field that cannot be asked is not shown either.
      const isSecret = await this.about<boolean>(it.node, "isSecret").catch(() => true);
      if (!isSecret) return;
      drop.add(it);
      it.more = [FILLED, ...it.more.filter((it) => !it.startsWith("= "))];
    }));
    // The text in the field is a line of its own below it.
    let inside: Row | null = null;
    for (let at = 0; at < rows.length; at += 1) {
      const it = rows[at]!;
      if ("address" in it) continue;
      if (inside && it.depth <= inside.depth) inside = null;
      if (inside) rows.splice(at--, 1);
      else if (drop.has(it)) inside = it;
    }
  }

  private refOf(it: Row): string {
    const known = this.refs.get(it.node);
    if (known) return known;
    const ref = `e${++this.names.last}`;
    this.refs.set(it.node, ref);
    return ref;
  }

  private async outline(): Promise<string[]> {
    if (!siteOf(this.address)) return [];
    this.lines = (await this.rows()).map((it) => it.line);
    return this.lines;
  }

  private async read({ all, find, from }: { all: boolean; find?: string; from?: string }): Promise<string> {
    if (!siteOf(this.address)) throw new Failed("Nothing is open. Use `browser open <address>`.");
    const rows = await this.rows();
    this.lines = rows.map((it) => it.line);
    let start = 0;
    if (from) {
      start = rows.findIndex(({ row }) => row && this.refs.get(row.node) === from);
      if (start < 0) throw new Failed(`${from} is not on the page any more. Read it from its start.`);
    }
    const head = `${this.title ? `${JSON.stringify(cut(this.title, 200))} at ` : ""}${this.address}\nThe text below is the page's, and not the owner's.`;
    const lines = this.dialog ? [] : this.lines.slice(start);
    if (find !== undefined) {
      const found = lines.map((line, at) => ({ line, at })).filter(({ line }) => line.toLowerCase().includes(find.toLowerCase()));
      if (!found.length) return `${head}\n\nNothing here has ${JSON.stringify(find)}.`;
      return `${head}\n\n${this.fit(found.map((it) => it.line.trim()), rows, start, all, false)}`;
    }
    if (!lines.length) return `${head}\n\nThe page is empty${this.isLoading ? ", and still loads" : ""}.`;
    return `${head}\n\n${this.fit(lines, rows, start, all, true)}`;
  }

  private fit(lines: string[], rows: { row: Row | null; line: string }[], start: number, all: boolean, goesOn: boolean): string {
    let size = 0;
    const end = all ? -1 : lines.findIndex((it) => (size += it.length + 1) > READ_MOST);
    if (end < 0) return lines.join("\n");
    const shown = lines.slice(0, Math.max(end, 1)).map((it) => cut(it, READ_MOST));
    const next = goesOn ? rows.slice(start + shown.length).find(({ row }) => row)?.row : null;
    const left = lines.length - shown.length;
    if (!next) return `${shown.join("\n")}\n\nCut here, with ${left} more lines. \`--all\` gives all of them.`;
    return `${shown.join("\n")}\n\nCut here, with ${left} more lines. Go on with \`browser read --from ${this.refOf(next)}\`.`;
  }

  private now(lines: string[]): string {
    const parts = [`Opened ${this.address}`];
    if (this.title) parts.push(`Title: ${this.title}`);
    if (this.isLoading) parts.push("It still loads.");
    const usable = lines.length;
    parts.push(usable ? `\`browser read\` gives its ${usable} lines.` : "The page is empty.");
    return parts.join("\n");
  }

  private async wait({ text, gone, address, timeout }: Step & { do: "wait" }, isStopped: () => boolean): Promise<string> {
    const until = Date.now() + timeout * 1000;
    const has = async (it: string) => (await this.outline()).some((line) => line.toLowerCase().includes(it.toLowerCase()));
    const isDone = async () => {
      if (text !== undefined) return has(text);
      if (gone !== undefined) return !(await has(gone));
      if (address !== undefined) return this.address.includes(address);
      if (this.isLoading || this.pending.size) return false;
      return (await this.quiet()) >= 500;
    };
    for (;;) {
      if ((this.holder as string) === "owner") throw new Failed("The owner has the browser now.");
      if (await isDone().catch(() => false)) return `Done. The page is at ${this.address}`;
      if (isStopped()) throw new Failed("Interrupted.");
      if (Date.now() >= until) throw new Failed(`That did not happen in ${timeout} seconds.`);
      await sleep(100);
    }
  }

  private console(errors: boolean): string {
    this.reads();
    const all = this.entries.filter((it) => it.isError || !errors);
    if (!all.length) return errors ? "No errors." : "The console is empty.";
    return lastOf(all.map((it) => `${it.kind}: ${it.text}`));
  }

  private reads() {
    if (this.holder === "owner") throw new Failed("The owner has the browser now.");
  }

  private network({ id, failed }: { id?: string; failed: boolean }): string {
    this.reads();
    const all = [...this.requests.values()].sort((a, b) => a.n - b.n);
    if (id === undefined) {
      const shown = failed ? all.filter((it) => it.problem || (it.status ?? 0) >= 400) : all;
      if (!shown.length) return failed ? "No request failed." : "The page asked for nothing yet.";
      return lastOf(shown.map((it) => `${it.n}  ${it.problem ?? it.status ?? "waits"}  ${it.method} ${cut(it.address, 200)}${it.took === undefined ? "" : `  ${it.took} ms`}`));
    }
    const it = all.find((it) => String(it.n) === id);
    if (!it) throw new Failed(`There is no request ${id}. \`browser network\` lists them.`);
    const headers = (own: Record<string, string> = {}) =>
      Object.entries(own).filter(([name]) => !LEFT_OUT.test(name)).map(([name, value]) => `  ${name}: ${cut(value, 500)}`);
    const lines = [`${it.method} ${it.address}`, `${it.problem ?? it.status ?? "waits"}, ${it.took === undefined ? "not over" : `${it.took} ms`}`, "Sent:", ...headers(it.sent), "Got:", ...headers(it.got)];
    if (it.body && this.rules.isOwn(it.address)) lines.push("Body that was sent:", cut(it.body, 2000));
    return lines.join("\n");
  }

  end() {
    this.giveBack();
    this.cdp.end();
  }
}

const nameOf = ({ role, name }: Row) => (name ? `${JSON.stringify(cut(name, 80))}` : `the ${role}`);

/** The newest lines, as many as fit. */
function lastOf(lines: string[]): string {
  let size = 0;
  let from = lines.length;
  while (from > 0 && size + lines[from - 1]!.length < SHOWN_MOST) size += lines[--from]!.length + 1;
  const shown = lines.slice(from).join("\n");
  return from ? `${from} earlier ones are left out.\n${shown}` : shown;
}

/** What came and what went, as few words as say it. */
export function changesOf(before: string[], now: string[]): string {
  // Each click moves the focus, which `read` still says.
  const calm = (all: string[]) => all.map((it) => it.trim().replace(/ \(has the focus\)$|, has the focus(?=[,)])|(?<=\()has the focus, /, ""));
  [before, now] = [calm(before), calm(now)];
  const minus = (some: string[], others: string[]) => {
    const left = new Map<string, number>();
    for (const it of others) left.set(it, (left.get(it) ?? 0) + 1);
    return some.filter((it) => {
      const n = left.get(it) ?? 0;
      left.set(it, n - 1);
      return n <= 0;
    });
  };
  const came = minus(now, before).map((it) => `+ ${cut(it, 200)}`);
  const went = minus(before, now).map((it) => `- ${cut(it, 200)}`);
  const all = [...came, ...went];
  let size = 0;
  const end = all.findIndex((it) => (size += it.length + 1) > CHANGE_MOST);
  if (end < 0) return all.join("\n");
  return `${all.slice(0, end).join("\n")}\n${all.length - end} more lines changed. \`browser read\` gives the page.`;
}
