import type * as Servo from "servo-protocol";
import type { Host } from "./host";
import { spelled } from "./seen";
import { Problem } from "./server";
import { Store } from "./store";
import { sentence } from "./words";

/** The version of the standard (MCP Apps) that views are spoken to in. */
const VERSION = "2026-01-26";
/** So long a view has to say that it is there, in milliseconds. */
const COMES = 10_000;
/** A page that never speaks to the app, such as one without a script, shows after so long. */
const SILENT = 1500;
/** What a page without anything in it is not higher than. */
const EMPTY = 16;
/** So high a view can be in the conversation. What is more scrolls in it. */
const MOST = 2000;
/** How high one is taken to be before it was ever shown. */
export const USUAL = 160;
/** What a view says for the model, and for the message field. */
const SAID = 20_000;
/** So long after the keyboard went to a view the app waits to hear why, and so long Tab is why. */
const WHY = 60;
/** A page that takes the keyboard more often than this is stopped. Many take it once, as they begin. */
const TAKES = 3;
/** A view can put words into the message field only so often. */
const PUTS = 2000;

type Id = string | number;
interface Call { jsonrpc: "2.0"; id?: Id; method?: unknown; params?: Record<string, unknown>; result?: unknown }

/** What an app has to say of itself to a view. */
export interface Look { theme: "light" | "dark"; variables: Record<string, string> }
export type Mode = "inline" | "fullscreen";

/** Refused in the words of JSON-RPC. */
class Refused extends Error {
  constructor(readonly code: number, message: string) {
    super(message);
  }
}

const isObject = (it: unknown): it is Record<string, unknown> => typeof it === "object" && it !== null && !Array.isArray(it);
/** The words in the content of a message or a context. */
function wordsOf(content: unknown): string {
  const parts = Array.isArray(content) ? content : [content];
  return parts.flatMap((it) => (isObject(it) && it.type === "text" && typeof it.text === "string" ? [it.text] : [])).join("\n\n").trim();
}
const siteName = (site: string) => site.replace(/^[a-z]+:\/\//, "");
/** The tool that a view is of. Called again, it is the same view with a new page. */
export const keyOf = (it: { server: string; tool: string }) => `${it.server} ${it.tool}`;
export const titleOf = (it: { title: string }) => sentence(spelled(it.title));

/** One view in its frame. */
export class Seat extends Store {
  stage: "coming" | "asks" | "there" | "failed" = "coming";
  page: Servo.McpViewPage | null = null;
  height: number;
  /** Whether it can use the whole window. */
  canFill = false;
  /** Counts its frames, since one that failed gets another. */
  round = 0;
  private frame: HTMLIFrameElement | null = null;
  private look: Look | null = null;
  private mode: Mode = "inline";
  private told = "";
  private loads = 0;
  private saysHeight = false;
  /** Whether it has what its tool gave. */
  private isGiven = false;
  /** Whether it began to speak as the standard says. */
  private speaks = false;
  isOver = false;
  /** What only the frame knows, and not the page in it. */
  private key = "";
  /** The owner went into it, with a press or Tab. A script can take the keyboard as well. */
  private isOwners = false;
  private tabAt = -Infinity;
  private takings = 0;
  /** What had the keyboard before, and when it lost it. */
  private had: { it: unknown; at: number } | null = null;
  private timers = new Set<ReturnType<typeof setTimeout>>();

  constructor(readonly facts: Servo.McpViewFacts, private readonly of: McpViews) {
    super();
    this.height = of.heightOf(facts);
  }

  /** Read its page. What is asked about sites comes first. */
  async begins() {
    const { round } = this;
    this.isOver = false;
    try {
      await this.of.ready();
      const page = await this.of.around.ask("mcp_view.get", { id: this.facts.id });
      if (this.isOver || round !== this.round) return;
      const { sites } = page;
      if (sites && sites.is_allowed == null) {
        this.stage = "asks";
        this.of.waits(this, sites);
        return this.changed();
      }
      const allowed = this.allowedOf(page);
      if (allowed.length) await this.of.around.host().reachesSites?.(allowed);
      if (this.isOver || round !== this.round) return;
      this.page = page;
      this.stage = "coming";
      this.later(COMES, () => this.stage === "coming" && this.fails());
    } catch {
      if (this.isOver || round !== this.round) return;
      this.fails();
    }
    this.changed();
  }
  again() {
    this.leaves();
    this.round += 1;
    this.page = null;
    this.stage = "coming";
    this.told = "";
    this.loads = this.takings = 0;
    this.canFill = this.saysHeight = this.speaks = this.isGiven = false;
    this.changed();
    void this.begins();
  }
  ends() {
    this.isOver = true;
    this.leaves();
    this.of.waitsNoMore(this);
  }
  private leaves() {
    for (const it of this.timers) clearTimeout(it);
    this.timers.clear();
    // A view can save something, where its frame stays for a moment.
    if (this.frame && this.stage === "there") this.post({ id: "ends", method: "ui/resource-teardown", params: { reason: "It is not shown here any more" } });
    window.removeEventListener("message", this.heard);
    for (const [name, act] of this.watched) window.removeEventListener(name, act, true);
    this.isOwners = false;
    this.frame = null;
  }
  private later(ms: number, act: () => void) {
    const timer = setTimeout(() => {
      this.timers.delete(timer);
      act();
    }, ms);
    this.timers.add(timer);
  }
  private fails() {
    this.leaves();
    this.stage = "failed";
    this.of.left(this);
    this.changed();
  }
  private isThere() {
    if (this.stage !== "coming") return;
    this.stage = "there";
    this.changed();
  }

  /** What its frame may reach. */
  get sites() {
    const { sites } = this.page ?? {};
    return sites?.is_allowed ? { connect: sites.connect ?? [], resources: sites.resources ?? [] } : { connect: [], resources: [] };
  }
  private allowedOf = ({ sites }: Servo.McpViewPage) => (sites?.is_allowed ? [...new Set([...(sites.connect ?? []), ...(sites.resources ?? [])])] : []);

  /** The frame is loaded, and then once more with the page in it. One that left for another page gets nothing more. */
  takes(frame: HTMLIFrameElement, look: Look) {
    if (!this.page || this.isOver) return;
    this.loads += 1;
    if (this.loads > 2) return this.fails();
    if (this.frame) return;
    this.frame = frame;
    this.look = look;
    this.key = crypto.randomUUID();
    window.addEventListener("message", this.heard);
    for (const [name, act] of this.watched) window.addEventListener(name, act, true);
    // It has no origin that could be named. Only the document that the app put there is listening.
    frame.contentWindow?.postMessage({ html: this.page.html, theme: look.theme, key: this.key }, "*");
  }

  /**
   * A page that takes the keyboard by itself does not keep it, since what the owner types for the message field would go to
   * it. What the app sees is only that its window lost the keyboard to the frame.
   */
  private readonly watched: [string, (event: Event) => void][] = [
    ["keydown", (it) => (it as KeyboardEvent).key === "Tab" && (this.tabAt = performance.now())],
    ["focusin", (it) => it.target !== this.frame && (this.isOwners = false)],
    ["focus", (it) => it.target !== this.frame && (this.isOwners = false)],
    ["focusout", (it) => (this.had = { it: it.target, at: performance.now() })],
    ["blur", (it) => {
      if (it.target !== window || document.activeElement !== this.frame) return;
      if (performance.now() - this.tabAt < 4 * WHY) this.isOwners = true;
      const from = this.had && performance.now() - this.had.at < WHY ? (this.had.it as HTMLElement) : null;
      this.later(WHY, () => {
        if (this.isOwners || document.activeElement !== this.frame || !document.hasFocus()) return;
        if (from?.isConnected) from.focus({ preventScroll: true });
        else this.frame?.blur();
        this.takings += 1;
        if (this.takings > TAKES) this.fails();
      });
    }],
  ];

  /** How it looks or how much room it has is not what it was. */
  looks(look: Look | null, mode: Mode) {
    if (look) this.look = look;
    this.mode = mode;
    if (this.stage !== "there" || !this.frame) return;
    const context = this.context();
    const now = JSON.stringify(context);
    if (now === this.told) return;
    this.told = now;
    this.post({ method: "ui/notifications/host-context-changed", params: context });
  }
  private context() {
    const { frame, look, mode } = this;
    return {
      theme: look?.theme, styles: { variables: look?.variables ?? {} }, displayMode: mode,
      containerDimensions: { width: frame?.clientWidth ?? 0, ...(mode === "fullscreen" ? { height: frame?.clientHeight ?? 0 } : { maxHeight: MOST }) },
    };
  }

  private post(it: object) {
    this.frame?.contentWindow?.postMessage({ jsonrpc: "2.0", ...it }, "*");
  }

  /** What a view says to the app. A view can say any of it, also what makes no sense. */
  private readonly heard = (event: MessageEvent) => {
    if (!this.frame || event.source !== this.frame.contentWindow || !isObject(event.data)) return;
    const it = event.data;
    if (it.jsonrpc !== "2.0") {
      // What the frame itself says.
      if (typeof it.height === "number") this.isHigh(it.height, false);
      else if (it.pressed === this.key) this.isOwners = true;
      else if (typeof it.opens === "string") void this.of.links(it.opens);
      return;
    }
    const { id, method, params } = it as unknown as Call;
    if (typeof method !== "string") return;
    const given = isObject(params) ? params : {};
    if (id === undefined || id === null) return this.hears(method, given);
    const { frame } = this;
    this.answers(method, given).then(
      (result) => frame === this.frame && this.post({ id, result }),
      (error: unknown) => {
        const { code, message } = error instanceof Refused ? error : { code: -32000, message: Problem.of(error).message };
        if (frame === this.frame) this.post({ id, error: { code, message } });
      },
    );
  };

  private hears(method: string, params: Record<string, unknown>) {
    switch (method) {
      case "ui/notifications/initialized": {
        // One that took long can be in view already.
        if (!this.page || this.isGiven) return;
        this.isGiven = true;
        this.post({ method: "ui/notifications/tool-input", params: { arguments: this.page.arguments ?? {} } });
        this.post({ method: "ui/notifications/tool-result", params: this.page.result ?? { content: [] } });
        // It draws what it was given first, and then says how high it is.
        this.later(SILENT / 10, () => this.isThere());
        return;
      }
      case "ui/notifications/size-changed": return this.isHigh(params.height, true);
      default: return;
    }
  }

  private isHigh(height: unknown, isSaid: boolean) {
    if (typeof height !== "number" || !Number.isFinite(height)) return;
    if (!isSaid && this.stage === "coming") this.later(SILENT, () => this.height > EMPTY && !this.saysHeight && !this.speaks && this.isThere());
    // Its own word counts, and in the whole window it has the height that it was given.
    if ((!isSaid && this.saysHeight) || this.mode === "fullscreen") return;
    if (isSaid) this.saysHeight = true;
    const now = Math.min(Math.max(Math.ceil(height), 0), MOST);
    if (now === this.height) return;
    this.height = now;
    this.of.isHigh(this.facts, now);
    this.changed();
  }

  private async answers(method: string, params: Record<string, unknown>): Promise<unknown> {
    const { ask } = this.of.around;
    const { id } = this.facts;
    switch (method) {
      case "ping": return {};
      case "ui/initialize": {
        this.speaks = true;
        const able = isObject(params.appCapabilities) ? params.appCapabilities.availableDisplayModes : null;
        this.canFill = Array.isArray(able) && able.includes("fullscreen");
        this.changed();
        return {
          protocolVersion: VERSION,
          hostInfo: { name: "servo", version: "1" },
          hostCapabilities: {
            openLinks: {}, serverTools: {}, serverResources: {}, logging: {}, message: { text: {} }, updateModelContext: { text: {} },
            sandbox: { csp: { connectDomains: this.sites.connect, resourceDomains: this.sites.resources } },
          },
          hostContext: {
            ...this.context(), ...(this.page?.tool ? { toolInfo: { tool: this.page.tool } } : {}),
            availableDisplayModes: ["inline", "fullscreen"], locale: navigator.language, timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone, platform: "desktop",
          },
        };
      }
      case "tools/call": {
        if (typeof params.name !== "string") throw new Refused(-32602, "This names no tool");
        return (await this.of.during(ask("mcp_view.call", { id, tool: params.name, arguments: (isObject(params.arguments) ? params.arguments : {}) as never }))).result;
      }
      case "resources/read": {
        if (typeof params.uri !== "string") throw new Refused(-32602, "This names no resource");
        return (await ask("mcp_view.read", { id, uri: params.uri })).result;
      }
      case "ui/open-link": {
        if (typeof params.url !== "string" || !(await this.of.links(params.url))) throw new Refused(-32000, "The link was not opened");
        return {};
      }
      case "ui/message": {
        if (!this.of.puts(wordsOf(params.content))) throw new Refused(-32000, "The message was not taken");
        return {};
      }
      case "ui/update-model-context": {
        const words = wordsOf(params.content) || (params.structuredContent === undefined ? "" : JSON.stringify(params.structuredContent));
        this.of.says(this.facts, words);
        return {};
      }
      case "ui/request-display-mode": {
        // Only where the owner just was in it, as a page could take the window by itself otherwise.
        if (params.mode === "fullscreen" && this.canFill && this.isOwners && document.activeElement === this.frame) this.of.fills(this.facts.id);
        else if (params.mode === "inline" && this.mode === "fullscreen") this.of.fills(null);
        return { mode: this.of.whole === this.facts.id ? "fullscreen" : "inline" };
      }
      default: throw new Refused(-32601, `Servo does not know ${method.slice(0, 80)}`);
    }
  }
}

/** What a view wants to load from elsewhere, as it is asked. */
export interface Asks { title: string; why: string; sites: string[] }

/** What a view says for the model. */
export interface Words { of: string; text: Servo.OutsideText }

export interface Around {
  /** Ask the session, while it is open. A view never opens one. */
  ask<M extends keyof Servo.SessionCalls>(method: M, params: Servo.SessionCalls[M]["params"]): Promise<Servo.SessionCalls[M]["reply"]>;
  /** Open the session, as the owner wants something of it. */
  open(): Promise<unknown>;
  host(): Host;
  /** Put words into the message field. */
  puts(words: string): void;
  fails(problem: Problem): void;
}

/** The views of MCP servers in one session: in the conversation, and pinned above the message field. */
export class McpViews extends Store {
  pinned: Servo.McpViewFacts[] = [];
  /** The one of them that is in front. */
  private at: string | null = null;
  isMinimized = false;
  /** The view that has the whole window. */
  whole: string | null = null;
  /** An address that a view wants to open, until the owner says. */
  link: string | null = null;
  private linked: ((isOpened: boolean) => void) | null = null;
  /** Older ones that the owner opened. */
  private opened = new Set<string>();
  private heights = new Map<string, number>();
  /** Those that wait for the owner, with what they ask. */
  private waiting = new Map<Seat, Servo.McpViewSites>();
  /** What each view last said for the model, until a message goes. */
  private words = new Map<string, Words | null>();
  /** Whether the session is open. Looking at one that is not does not open it, so its views are lines. */
  isLive = false;
  /** The owner wants to see the pinned ones of a session that is not open. */
  private isWanted = false;
  private calls = 0;
  private putAt = -Infinity;

  constructor(readonly around: Around) {
    super();
  }

  begins() {
    this.isLive = true;
    this.changed();
    this.around.ask("mcp_view.list", {}).then((it) => this.changes(it), () => {});
  }
  ends() {
    this.link = this.whole = null;
    this.linked?.(false);
    this.linked = null;
    this.opened.clear();
    this.isLive = this.isWanted = false;
    this.changed();
  }
  /** Once the session is open. */
  async ready() {
    if (!this.isLive) await this.around.open();
  }
  /** Whether one of them waits for its server. */
  get isBusy() {
    return this.calls > 0;
  }
  async during<T>(call: Promise<T>): Promise<T> {
    this.calls += 1;
    try {
      return await call;
    } finally {
      this.calls -= 1;
    }
  }

  seat = (facts: Servo.McpViewFacts) => new Seat(facts, this);
  heightOf = (it: Servo.McpViewFacts) => this.heights.get(it.id) ?? this.heights.get(keyOf(it)) ?? USUAL;
  isHigh(it: Servo.McpViewFacts, height: number) {
    this.heights.set(it.id, height);
    this.heights.set(keyOf(it), height);
  }

  // The conversation

  isPinned = (it: Servo.McpViewFacts) => this.pinned.some((one) => keyOf(one) === keyOf(it));
  isOpened = (id: string) => this.opened.has(id);
  /** Open or fold an older one, or bring a pinned one forward. */
  presses(it: Servo.McpViewFacts) {
    if (this.isPinned(it)) return this.goes(it);
    this.opened.add(it.id);
    this.changed();
  }
  folds(it: Servo.McpViewFacts) {
    this.opened.delete(it.id);
    this.changed();
  }
  fills(id: string | null) {
    if (this.whole === id) return;
    this.whole = id;
    this.changed();
  }
  /** One that failed is not in the whole window. */
  left(seat: Seat) {
    if (this.whole === seat.facts.id) this.fills(null);
  }

  // Above the message field

  get front() {
    return this.pinned.find((it) => keyOf(it) === this.at) ?? this.pinned.at(-1) ?? null;
  }
  goes(it: Servo.McpViewFacts) {
    this.at = keyOf(it);
    this.minimizes(false);
  }
  /** Whether the pinned ones show more than their names. */
  get isUp() {
    return !this.isMinimized && (this.isLive || this.isWanted);
  }
  minimizes(is: boolean) {
    this.isMinimized = is;
    this.isWanted = !is;
    this.changed();
  }
  changes({ pinned }: Servo.McpViews) {
    this.pinned = pinned;
    this.changed();
  }
  pins(it: Servo.McpViewFacts, is: boolean) {
    const was = this.pinned;
    const others = was.filter((one) => keyOf(one) !== keyOf(it));
    this.fills(null);
    this.pinned = is ? [...others, it] : others;
    if (is) this.goes(it);
    else this.changed();
    this.ready().then(() => this.around.ask("mcp_view.pin", { id: it.id, is_pinned: is })).catch((error: unknown) => {
      this.pinned = was;
      this.changed();
      this.around.fails(Problem.of(error));
    });
  }

  // What a view asks

  waits(seat: Seat, sites: Servo.McpViewSites) {
    this.waiting.set(seat, sites);
    this.changed();
  }
  waitsNoMore(seat: Seat) {
    if (this.waiting.delete(seat)) this.changed();
  }
  get asks(): Asks | null {
    const [first] = this.waiting;
    if (!first) return null;
    const [{ facts }, { connect = [], resources = [] }] = first;
    const sites = [...new Set([...connect, ...resources].map(siteName))];
    const named = sites.length === 1 ? sites[0] : `${sites.length} sites`;
    return { title: `Let the “${titleOf(facts)}” view load from ${named}?`, why: `The server says its view needs ${sites.length === 1 ? "it" : "them"}. If it ever wants another site, Servo asks again.`, sites };
  }
  /** The answer counts for all that ask the same, so each of them looks again. */
  answers(isAllowed: boolean) {
    const all = [...this.waiting.keys()];
    const [first] = all;
    if (!first) return;
    this.waiting.clear();
    this.changed();
    this.around.ask("mcp_view.sites", { id: first.facts.id, is_allowed: isAllowed }).catch((error: unknown) => this.around.fails(Problem.of(error))).finally(() => {
      for (const it of all) if (!it.isOver) it.again();
    });
  }

  /** Whether the owner opened it, once they said. */
  links(address: string): Promise<boolean> {
    // A page can press its own links, so one at a time, and never over a question.
    if (this.link !== null || !/^https?:\/\//.test(address) || address.length > 4000) return Promise.resolve(false);
    this.link = address;
    this.changed();
    return new Promise((done) => (this.linked = done));
  }
  answered(isOpened: boolean) {
    this.link = null;
    this.linked?.(isOpened);
    this.linked = null;
    this.changed();
  }
  puts(words: string) {
    const now = performance.now();
    if (!words || words.length > SAID || now - this.putAt < PUTS) return false;
    this.putAt = now;
    this.around.puts(words);
    return true;
  }
  says(it: Servo.McpViewFacts, words: string) {
    const of = keyOf(it);
    this.words.set(of, words ? { of, text: { from: `mcp-${it.server}`, text: words.slice(0, SAID) } } : null);
  }
  /** What goes along with the next message of the owner. */
  taken(): Words[] {
    const all = [...this.words.values()].filter((it) => it !== null);
    this.words.clear();
    return all;
  }
  /** That message did not go. What a view said since is newer, also when that was nothing. */
  back(all: Words[]) {
    for (const it of all) if (!this.words.has(it.of)) this.words.set(it.of, it);
  }
}
