import type * as Servo from "servo-protocol";
import type { Host, StoreFile } from "../model/host";
import { changes } from "./scene-changes";
import { files } from "./scene-files";
import { commands } from "./scene-commands";
import { COMMANDS, MODELS, ROOTS, ROWS, SCENES, SPACES, type Scene } from "./scene-data";

/**
 * A stand-in for `servo rpc` that plays the scenes of the design, so that a browser can draw the page
 * beside the design's own boards. `?scene=` names one. It is not in the app.
 */
export class SceneHost implements Host {
  private heard: (lines: string[]) => void = () => {};
  private readonly at = new URLSearchParams(location.search);
  private readonly scene: Scene;

  constructor() {
    // A test can say anything that `servo rpc` could.
    Object.assign(window, { ask: this.ask, tell: (method: string, params: unknown) => this.tell(method, params) });
    this.scene = SCENES[this.at.get("scene") ?? "thought"] ?? SCENES.thought!;
    localStorage.setItem("session", this.scene.session);
  }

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
    const { id, method, params } = JSON.parse(line) as { id?: number; method: string; params: { id?: string } };
    if (id === undefined || !method || this.scene.isSilent) return;
    queueMicrotask(() => {
      try {
        const result = this.answer(method, params);
        // What has to wait, such as a page that is open, is not answered.
        if (result !== undefined) this.say({ id, result });
      } catch (error) {
        this.say({ id, error: { code: -32000, message: (error as Error).message } });
      }
      if (method === "session.view.open") this.play();
    });
  }

  private answer(method: string, params: { id?: string }): unknown {
    const { scene } = this;
    switch (method) {
      case "hello": return { home: "/Users/sam", protocol: 1, version: "0.0.0" } satisfies Servo.Welcome;
      case "config.app": return { bash_verbosity: "command", transcript_verbosity: "compact" };
      case "workspaces.list": return { workspaces: SPACES };
      case "sessions.watch": return { sessions: [] };
      case "sessions.list": return { more: false, sessions: ROWS } satisfies Servo.SessionList;
      case "sessions.read": return { blocks: scene.blocks } satisfies Servo.BlockPage;
      case "sessions.open":
        return scene.needs ? { needs: scene.needs } : { opened: { handle: "h", id: params.id ?? "made" } };
      case "session.view.open":
        return { blocks: scene.blocks, position: 0, queue: scene.queue ?? [] } satisfies Servo.ViewMoment;
      case "session.spending.totals": return { totals: { cost: scene.cost ?? 0, messages: {} } };
      case "session.context.use": return { used: scene.full ?? 0, window: 100 } satisfies Servo.ContextUse;
      case "models.list":
      case "session.session.models": return MODELS;
      case "session.permission.covers": return { covers: true };
      default: {
        const name = method.replace(/^session\./, "");
        const given = ((params as { params?: object }).params ?? params) as { name?: string };
        if (name === "slash.run") this.isUndoing = given.name === "undo";
        return files(method, given) ?? (this.isUndoing || name.startsWith("changes") ? this.changes : this.commands)(name, given);
      }
    }
  }
  private isUndoing = false;
  private asked = 0;
  private ask = (method: string, params: unknown) => {
    this.asked -= 1;
    this.say({ id: this.asked, method: `session.${method}`, params: { handle: "h", params } });
  };
  private changes = changes(this.ask);
  private commands = commands((method, params) => this.tell(method, params), this.ask);

  private play() {
    const { scene } = this;
    const row = ROWS.find((it) => it.id === scene.session);
    this.tell("state", {
      activity: { phase: scene.isWorking ? "working" : "idle" },
      commands: COMMANDS,
      model: {
        name: "anthropic/claude-opus-5-6",
        reasoning: { effort: "high", supported: ["low", "medium", "high", "xhigh", "max"] },
      },
      permissions: { files_enforced: false, mode: "auto", mode_source: "default" },
      session: { id: scene.session, branch: row?.branch ?? null },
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
    return JSON.stringify({ roots: ROOTS, sessions: ROWS.map((it) => it.id), showsTerminal: false, closed: [] });
  }
  async write() {}
  async chooseFolder() {
    return null;
  }
  async chooseFiles() {
    return [];
  }
  async copiedFiles() {
    return [];
  }
  drops(_: (paths: string[]) => void, over: (isOver: boolean) => void) {
    (window as { drag?: unknown }).drag = over;
    return () => {};
  }
  openLink() {}
  reveal() {}
  edit() {}
  picks(heard: (name: string) => void) {
    (window as { pick?: unknown }).pick = heard;
  }
  quit() {}
}
