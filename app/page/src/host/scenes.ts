import { Problem } from "../model/server";
import * as Servo from "servo-protocol";
import type { Given } from "../model/attach";
import type { Chromium } from "../model/browser/views";
import { type Host, type OwnWindow, type Press, type Standing, type StoreFile, closes } from "../model/host";
import type { Look, LookChange } from "../model/look";
import type { Asked as Said, Known, PanelHost, Shows, Told } from "../model/quick";
import type { KeyRefusal } from "../model/shortcut";
import { agents } from "./scene-agents";
import { automate } from "./scene-automate";
import { canvases } from "./scene-canvases";
import { mcpViews } from "./scene-views";
import { changes } from "./scene-changes";
import { files } from "./scene-files";
import { inspected } from "./scene-inspect";
import { learn } from "./scene-learn";
import { manage } from "./scene-manage";
import { pulls } from "./scene-pulls";
import { commands } from "./scene-commands";
import { PLANS, planPage } from "./scene-plan";
import { call } from "./scene-calls";
import { CHOICES, COMMANDS, CONFIGURED, MODELS, REVIEWERS, ROOTS, ROWS, SCENES, SPACES, TESTED, TRUST, type Scene, user } from "./scene-data";
import { tree } from "./scene-tree";
import { owned } from "./scene-owned";
import { SETTINGS } from "./scene-settings";
import { apps, scripts } from "./scene-scripts";
import { shells } from "./scene-shells";
import { voice } from "./scene-voice";
import { widgets } from "./scene-widgets";
import { viewAt } from "./view-at";

interface Asked {
  id?: string;
  name?: string;
  answer?: unknown;
}

function ownWindow(layout: string): OwnWindow {
  const [left, right] = layout.split(":").map((it) => it.split(",").filter(Boolean) as Press[]);
  const own: OwnWindow = { left: left!, right: right!, press: (it) => console.info(it), grows: () => {} };
  return new URLSearchParams(location.search).has("settings") ? closes(own) : own;
}

/**
 * A stand-in for `servo rpc` that plays the scenes of the design, so that a browser can draw the page
 * beside the design's own boards. `?scene=` names one. It is not in the app.
 */
export class SceneHost implements Host {
  private heard: (lines: string[]) => void = () => {};
  private readonly at = new URLSearchParams(location.search);
  private readonly scene: Scene;

  /** Whoever draws the scene can lend a browser. */
  readonly chromium = this.at.has("linux") ? undefined! : (window as { chromium?: Chromium }).chromium!;

  readonly shells = shells;
  readonly apps = this.at.has("linux") ? undefined! : apps;

  readonly frame = this.at.has("linux") ? undefined! : "/frame.html";
  readonly view = this.at.has("linux") ? undefined! : viewAt("/view.html");

  readonly microphoneSettings = this.at.has("linux") ? undefined! : () => {};
  /** An update as `?attention=update` has it, which takes a moment to install. */
  readonly updates = this.at.has("linux") ? {
    found: async () => (this.waitsFor("update") || this.waitsFor("update-failed") ? "1.2.0" : null),
    install: async () => {
      await new Promise((done) => setTimeout(done, 1_500));
      if (this.waitsFor("update-failed")) throw "apt did not install Servo 1.2.0";
      return true;
    },
  } : undefined!;
  /** `&linux` shows the window of Linux, and `&linux=close:` one whose desktop has only that button, and on the left. */
  readonly window = this.at.has("linux") ? ownWindow(this.at.get("linux") || ":minimize,maximize,close") : undefined!;

  constructor() {
    // A test can say anything that `servo rpc` could.
    Object.assign(window, { ask: this.ask, tell: (method: string, params: unknown) => this.tell(method, params) });
    this.scene = { ...SCENES, ...PLANS }[this.at.get("scene") ?? "thought"] ?? SCENES.thought!;
    localStorage.setItem("session", this.scene.session);
    call(this.at.get("calls") ?? "");
    this.settles(1000);
  }
  /**
   * Tell tests, as `unsettled`, when nothing opens by itself any more: `after` this time in the page, or once what it returns is called. What is there
   * then is drawn first.
   */
  private settles(after: number) {
    const own = window as { unsettled?: number };
    own.unsettled = (own.unsettled ?? 0) + 1;
    let isOver = false;
    const over = () => {
      if (isOver) return;
      isOver = true;
      requestAnimationFrame(() => requestAnimationFrame(() => (own.unsettled! -= 1)));
    };
    setTimeout(over, after);
    return over;
  }
  /** The app looked for changed files, for which it opens the side panel. */
  private sought = () => {};

  async start(heard: (lines: string[]) => void) {
    this.heard = heard;
  }
  private say(message: object) {
    this.heard([JSON.stringify({ jsonrpc: "2.0", ...message })]);
  }
  private tell(method: string, params: unknown) {
    this.say({ method: `session.${method}`, params: { handle: "h", params } });
  }

  send(line: string) {
    const { id, method, params } = JSON.parse(line) as { id?: number; method: string; params: Asked };
    if (id === undefined || !method || this.scene.isSilent) return;
    // `?wait=` names calls that never get an answer, to see what stands there until then.
    if (this.at.get("wait")?.split(",").includes(method)) return;
    queueMicrotask(() => {
      try {
        const result = this.answer(method, params);
        // What has to wait, such as a page that is open, is not answered.
        if (result !== undefined) this.say({ id, result });
        if (method === "session.changes") this.sought();
      } catch (error) {
        this.say({ id, error: { code: -32000, message: (error as Error).message, data: { message: (error as Error).message, ...(error instanceof Problem ? { code: error.code } : {}) } } });
      }
      if (method === "session.view.open" && !(params as { params: { agent?: string } }).params.agent) {
        this.play();
        // It looks half a second after it has drawn what a command did. In a session without commands it never does.
        this.sought = this.settles(2000);
      }
    });
  }

  private answer(method: string, params: Asked): unknown {
    const { scene } = this;
    if (method === "prompts.list") return { prompts: [] };
    if (method.startsWith("voice.")) return this.voice(method) ?? undefined;
    const shown = this.widgets.answer(method, (params.name === undefined ? ((params as { params?: Asked }).params ?? {}) : params) as Asked);
    if (shown) return shown;
    const canvas = this.canvases.answer(method, (params as { params?: { name?: string } }).params ?? {});
    if (canvas) return canvas;
    const view = this.mcpViews.answer(method, (params as { params?: object }).params ?? {});
    if (view) return view;
    // The scenes have other providers than the window for the settings.
    const own = (this.at.has("settings") || this.at.get("scene") === "named") && owned(method, params as Record<string, unknown>);
    if (own) return own;
    if (this.at.has("settings") && Object.hasOwn(SETTINGS, method)) return SETTINGS[method];
    const inSession = (params as { params?: { agent?: string } }).params ?? {};
    const other = scene.hasOthers && this.others.answer(method.replace(/^session\./, ""), inSession);
    if (other) return other;
    const steps = inspected(method, params as Parameters<typeof inspected>[1]);
    if (steps) return steps;
    const learned = this.learned(method, params as Record<string, unknown>);
    if (learned) return learned;
    const automated = this.automated.answer(method, params as Record<string, unknown>);
    if (automated) return automated;
    const managed = manage(method, params as Record<string, unknown>);
    if (managed) return managed;
    const scripted = scripts(method, params);
    if (scripted) return scripted;
    const pulled = this.pulls(method, params as { root?: string; number?: number });
    if (pulled) return pulled;
    switch (method) {
      case "hello": return { home: "/Users/sam/.servo", user_home: "/Users/sam", protocol: Servo.PROTOCOL, version: "0.0.0" } satisfies Servo.Welcome;
      case "config.app": return SETTINGS[method];
      case "automations.news": return (this.waitsFor("automations") ? { ran: 4, unfinished: 1 } : { ran: 0, unfinished: 0 }) satisfies Servo.AutomationNews;
      case "attention.read": return { memories: this.waitsFor("memories") ? 2 : 0, suggestions: this.waitsFor("suggestions") ? 3 : 0 } satisfies Servo.Attention;
      case "workspaces.list": return { workspaces: SPACES };
      case "sessions.watch": return { sessions: [] };
      case "sessions.list": return { more: false, sessions: [...ROWS, ...[scene.handed, scene.own].filter((it) => !!it)] } satisfies Servo.SessionList;
      case "sessions.read":
        if (scene.handedFor && params.id === scene.handed?.id) return { blocks: [user("Finish the refund flow.", { handed_off: scene.handedFor })] } satisfies Servo.BlockPage;
        return { blocks: this.blocks, ...(scene.plan ? { plan: scene.plan } : {}) } satisfies Servo.BlockPage;
      case "sessions.open":
        return scene.needs ? { needs: scene.needs } : { opened: { handle: "h", id: params.id ?? "made" } };
      case "session.view.open":
        return { blocks: this.blocks, position: 0, queue: scene.queue ?? [], ...(scene.plan ? { plan: scene.plan } : {}) } satisfies Servo.ViewMoment;
      case "session.spending.totals": return { totals: { cost: scene.cost ?? 0, messages: {} } };
      case "session.context.use": return { used: (scene.full ?? 0) * 1e4, window: 1e6, parts: [["System prompt", 340], ["Tools", 374], ["Commands", 620], ["Skills", 1100], ["Agents", 260], ["Workflows", 180], ["Context files", 1400], ["MCP servers", 150], ["Conversation", 31_000], ["Command output", Math.max(0, (scene.full ?? 0) * 1e4 - 35_424)]].map(([name, tokens]) => ({ name, tokens }) as Servo.ContextPart) } satisfies Servo.ContextUse;
      case "models.list": if (scene.hasNoModel) return { conversation_tokens: 0, current: "", providers: [] } satisfies Servo.ModelOffers;
      // falls through
      case "session.session.models": return MODELS;
      case "folders.open": return { root: (params as { path?: string }).path ?? TRUST.root } satisfies Servo.FolderRoot;
      case "folders.trust": return (params.answer || (params as { path?: string }).path !== TRUST.root ? {} : { needs: TRUST }) satisfies Servo.FolderTrust;
      case "providers.presets": return CHOICES;
      case "providers.list": return scene.isFirst || scene.hasNoModel ? { needs_setup: true, providers: [] } : CONFIGURED;
      case "providers.check":
        return { models: MODELS.providers.find((it) => it.name === params.name)?.models ?? [] } satisfies Servo.ProviderChecked;
      case "providers.set_key": return { models: [] } satisfies Servo.ProviderChecked;
      case "providers.reviewers": return REVIEWERS;
      case "browser.proxy": return { address: "127.0.0.1:9", password: "p", profile: "scene" } satisfies Servo.BrowserAdmitted;
      case "browser.tabs": return { names: 0, opened: 0 } satisfies Servo.BrowserTabs;
      case "browser.take": return { path: "/Users/sam/.servo/downloads/invoices-2026.zip" } satisfies Servo.TakenDownload;
      case "session.answer":
        if (scene.plan) this.tell("view.removed", { id: this.blocks.at(-1)!.id });
        if (scene.plan && JSON.stringify(params).includes('"send_back"')) this.tell("view.plan", { ...scene.plan, state: "planning", tasks: [] } satisfies Servo.PlanFacts);
        return {};
      case "session.browser.ask": return { decision: "once" } satisfies Servo.BrowserAllowed;
      case "browser.keep": case "session.browser.offer": return {};
      case "session.permission.covers": return { covers: true };
      case "session.output.read": {
        const { offset = 0 } = (params as { params?: { offset?: number } }).params ?? {};
        const next = TESTED.indexOf("\n", offset + 20_000) + 1;
        return { bytes: TESTED.length, text: TESTED.slice(offset, next || undefined), ...(next ? { next } : {}) } satisfies Servo.OutputPart;
      }
      default: {
        const name = method.replace(/^session\./, "");
        const given = ((params as { params?: object }).params ?? params) as { name?: string; path?: string; branch?: string; send_id?: string; queue_id?: string; text?: string };
        const waits = scene.isWorking && this.waits(name, given);
        if (waits) return waits;
        if (name === "slash.run" && given.name === "plan" && scene.plan?.state === "working") {
          this.ask("ui.page", planPage);
          return { outcome: "done" };
        }
        if (name === "slash.run") this.isUndoing = given.name === "undo";
        return this.tree(method, given) ?? files(method, given) ?? (this.isUndoing || /^(changes|workspaces\.(file_)?changes$)/.test(name) ? this.changes : this.commands)(name, given);
      }
    }
  }
  /** `?attention=` names what waits for the owner: memories, suggestions, automations, reviewer, backup, and with `&linux` update, or update-failed. */
  private waitsFor = (what: string) => !!this.at.get("attention")?.split(",").includes(what);
  private widgets = widgets(this.at);
  private mcpViews = mcpViews(this.at, (method, params) => this.tell(method, params));
  private voice = voice(this.at, (method, params) => this.say({ method, params }));
  private canvases = canvases(this.at, (method, params) => this.tell(method, params));
  private get blocks() {
    const { blocks } = this.scene;
    const after = (blocks.at(-1)?.order ?? 0) + 4096 * 1000;
    return [...blocks, ...this.canvases.note(after - 1), ...this.widgets.asks(after)];
  }
  private isUndoing = false;
  private queue: Servo.QueuedInput[] | null = null;
  /** During a turn, what is sent waits. */
  private waits(name: string, { send_id, queue_id, text = "" }: { send_id?: string; queue_id?: string; text?: string }) {
    const queue = (this.queue ??= this.scene.queue ?? []);
    if (name === "send") this.queue = [...queue, { id: send_id!, text, turn_id: "t" }];
    else if (name === "queue.take") this.queue = queue.filter((it) => it.id !== queue_id);
    else return null;
    this.tell("view.queue", { queue: this.queue } satisfies Servo.ViewQueue);
    return name === "send" ? {} : { ...queue.find((it) => it.id === queue_id) };
  }
  private get tree() {
    return (this.madeTree ??= tree(this.branch, this.at.has("linked"), this.at.has("meanwhile")));
  }
  /** The branch of every session that is opened. `?branch=` is another one. */
  private get branch() {
    return this.at.get("branch") ?? ROWS.find((it) => it.id === this.scene.session)?.branch ?? null;
  }
  private madeTree: ReturnType<typeof tree> | null = null;
  private asked = 0;
  private ask = (method: string, params: unknown) => {
    this.asked -= 1;
    this.say({ id: this.asked, method: `session.${method}`, params: { handle: "h", params } });
  };
  private automated = automate(this.at);
  private learned = learn(this.at);
  private pulls = pulls(this.at, (method, params) => this.say({ method, params }));
  private changes = changes(this.ask);
  private others = agents((method, params) => this.tell(method, params), this.automated.agents);
  private commands = commands((method, params) => this.tell(method, params), this.ask);

  private play() {
    const { scene } = this;
    this.tell("state", {
      activity: { phase: scene.isWorking ? "working" : "idle", ...(this.automated.activity ? { workflow: this.automated.activity } : {}) },
      commands: COMMANDS,
      model: {
        ...(this.waitsFor("backup") ? { main: "anthropic/claude-opus-5-6", name: "anthropic/claude-sonnet-5-6" } : { name: "anthropic/claude-opus-5-6" }),
        reasoning: { effort: "high", supported: ["low", "medium", "high", "xhigh", "max"] },
      },
      permissions: { files_enforced: false, mode: "auto", mode_source: "default", ...(this.waitsFor("reviewer") ? { reviewer: SILENT } : {}), ...(scene.sites ? { sites: scene.sites } : {}) },
      ...(scene.ports ? { ports: scene.ports } : {}),
      ...(this.widgets.shown ? { widgets: this.widgets.shown } : {}),
      session: { id: scene.session, branch: this.branch },
      ...(scene.hasOthers ? this.others.state() : {}),
    } satisfies Servo.State);
    const { later } = scene;
    if (!later) return;
    window.dispatchEvent(new Event("blur"));
    // The page notes what was there when the owner left, and that takes it a moment.
    setTimeout(() => later.forEach((it) => this.tell("view.block", it)), 50);
  }

  async close() {}
  kill() {}
  async read(file: StoreFile) {
    if (file === "drafts") return JSON.stringify({ [this.scene.session]: this.at.get("text") ?? "" });
    if (this.scene.isFirst || file === "edits" || file === "tabs") return null;
    return JSON.stringify({ roots: ROOTS, sessions: [...ROWS, ...(this.scene.own ? [this.scene.own] : [])].map((it) => it.id), closed: [] });
  }
  async write() {}
  async chooseFolder() {
    return this.scene.isFirst ? TRUST.root : null;
  }
  async chooseSave(name: string) {
    return `/Users/sam/Desktop/${name}`;
  }
  async saved(out: string) {
    return out;
  }
  async chooseFiles() {
    return [];
  }
  async copiedFiles() {
    return [];
  }
  drops(_: (files: Given[]) => void, over: (isOver: boolean) => void) {
    (window as { drag?: unknown }).drag = over;
    return () => {};
  }
  openLink() {}
  reveal() {}
  edit() {}
  picks(heard: (name: string) => void) {
    (window as { pick?: unknown }).pick = heard;
  }
  fills(heard: (isFull: boolean) => void) {
    (window as { fill?: unknown }).fill = heard;
  }
  async look(heard: (look: Look) => void) {
    let look: Look = { lights: "monotone", theme: "system", ...(JSON.parse(localStorage.getItem("look") ?? "{}") as Partial<Look>) };
    this.looked = heard;
    addEventListener("storage", (it) => it.key === "look" && heard(JSON.parse(it.newValue!) as Look));
    this.prefer = async (change) => {
      look = Object.fromEntries(Object.entries({ ...look, ...change }).filter(([, it]) => it != null)) as unknown as Look;
      localStorage.setItem("look", JSON.stringify(look));
    };
    return look;
  }
  private looked: (look: Look) => void = () => {};
  async prefer(_: LookChange) {}
  async fonts() {
    return { text: ["Avenir Next", "Charter", "Helvetica Neue", "Verdana"], code: ["Fira Code", "Menlo", "Monaco"] };
  }
  openSettings(page = "") {
    open(`?settings=${encodeURIComponent(page)}`, "settings", "width=940,height=780");
  }
  async notifying() {
    return (this.at.get("notices") ?? "on") as Standing;
  }
  async allowNotices() {
    return "on" as const;
  }
  noticeSettings() {}
  notify() {}
  withdraw() {}
  acted() {}
  fronts(heard: (isFront: boolean) => void) {
    heard(true);
  }
  show() {}
  settingsChanged() {}
  writeMessage(text: string) {
    (window.opener as { pick?: (name: string) => void } | null)?.pick?.(`write ${text}`);
  }
  drawn() {}
  quit() {}

  /** `?quick=quick` and `?quick=menu` open the panel. `trust` refuses what is sent, and `calm` has no session. */
  readonly panel: PanelHost = this.at.has("linux") ? undefined! : {
    tell: (said) => {
      const it = said as Said;
      const says = (told: Told) => setTimeout(() => this.toPanel(told), 0);
      if (it.is === "asks" && this.at.has("quote")) says({ is: "offers", offer: { quote: { text: "Two customers say the CSV export cuts off long names. It started after the March update, and only for names over 40 letters.", from: "Notes" } } });
      if (it.is === "asks" && this.at.has("folder")) says({ is: "offers", offer: { to: place("/Users/me/Code/reports", "reports", "folder", "gray"), asksFor: "~/Code/reports" } });
      if (it.is === "asks") says({ is: "known", known: this.at.has("calm") ? { ...QUICK, needs: [], works: [] } : QUICK });
      if (it.is !== "send") return;
      if (this.at.has("trust")) says({ is: "refused", n: it.n, why: { text: "Servo doesn’t trust Dotfiles yet. Your text stays here.", act: "Look at it", goes: true } });
      else says({ is: "sent", n: it.n });
    },
    told: (heard) => void (this.toPanel = heard),
    bar: () => {},
    opens: async (heard) => {
      const what = this.at.get("quick") as Shows | null;
      if (what) setTimeout(() => heard(what), 0);
      Object.assign(window, { panel: heard });
    },
    brings: () => {},
    brought: async () => null,
    open: () => (window as never as { panel: (what: Shows) => void }).panel("quick"),
    hide: () => {},
    records: () => {},
    takeKey: async (key) => {
      if (key === "Cmd+Space") return "system" satisfies KeyRefusal;
      await this.prefer({ quick: key });
      this.looked(JSON.parse(localStorage.getItem("look")!) as Look);
      return null;
    },
  };
  private toPanel: (told: Told) => void = () => {};
}

const SILENT: Servo.ReviewerReport = {
  chosen_by: "model.permissions", context: "call", model: "openrouter/gpt-5.6-nano",
  reviews: ["cargo test", "git status", "ls"].map((line) => ({ line, result: "failed" })),
};
const place = (root: string, name: string, icon: string, color: string) => ({ root, name, icon, color, session: null });
const [API, BILLING, WEB, DOTS] = [
  place("/api", "Public API", "zap", "teal"), place("/billing", "Billing", "credit-card", "amber"),
  place("/web", "Website", "folder", "blue"), place("/dots", "Dotfiles", "folder", "gray"),
] as const;
const MINUTE = 60_000;
const QUICK: Known = {
  needs: [
    { ...BILLING, session: "bill", name: "Export invoices as CSV", call: "permission", line: "Push to main?", since: Date.now() - 4.5 * MINUTE },
    { ...API, session: "rate", name: "Rate limiter", call: "question", line: "Which limit should admins get?", since: Date.now() - 12.5 * MINUTE },
    { ...WEB, session: "landing", name: "Landing page", call: "plan", line: "Rebuild the landing page", since: Date.now() - 21.5 * MINUTE },
    { ...API, session: "merge", name: "Webhook retries", call: "warning", line: "Auto-Merge is paused", since: Date.now() - 34.5 * MINUTE },
    { ...DOTS, session: "night", name: "Nightly cleanup", call: "error", line: "The provider is not answering", since: Date.now() - 48.5 * MINUTE },
  ],
  works: [
    { ...WEB, session: "deps", name: "Dependency update", call: null, line: null, since: Date.now() - 1.5 * MINUTE },
    { ...API, session: "imp", name: "Nightly import", call: null, line: null, since: Date.now() - 26.5 * MINUTE },
  ],
  fresh: [API, BILLING, WEB, DOTS],
};
