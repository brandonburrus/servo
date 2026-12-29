import type * as Servo from "servo-protocol";
import type { Host, StoreFile } from "../model/host";
import type { Look, LookChange } from "../model/look";
import { SETTINGS } from "./scene-settings";
import { MODELS, ROOTS, ROWS, SCENES, SPACES, type Scene } from "./scene-data";

/**
 * A stand-in for `servo rpc` that plays the scenes of the design, so that a browser can draw the page
 * beside the design's own boards. `?scene=` names one. It is not in the app.
 */
export class SceneHost implements Host {
  private heard: (lines: string[]) => void = () => {};
  private readonly at = new URLSearchParams(location.search);
  private readonly scene: Scene;

  constructor() {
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
    if (id === undefined || this.scene.isSilent) return;
    queueMicrotask(() => {
      this.say({ id, result: this.answer(method, params) });
      if (method === "session.view.open") this.play();
    });
  }

  private answer(method: string, params: { id?: string }): unknown {
    const { scene } = this;
    if (Object.hasOwn(SETTINGS, method)) return SETTINGS[method];
    switch (method) {
      case "hello": return { home: "/Users/sam", protocol: 1, version: "0.0.0" } satisfies Servo.Welcome;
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
      case "session.session.models": return MODELS;
      case "session.permission.covers": return { covers: true };
      default: return {};
    }
  }

  private play() {
    const { scene } = this;
    const row = ROWS.find((it) => it.id === scene.session);
    this.tell("state", {
      activity: { phase: scene.isWorking ? "working" : "idle" },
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
  openLink() {}
  reveal() {}
  picks(heard: (name: string) => void) {
    (window as { pick?: unknown }).pick = heard;
  }
  async look(heard: (look: Look) => void) {
    let look: Look = { glass: false, lights: "monotone", theme: "system", ...(JSON.parse(localStorage.getItem("look") ?? "{}") as Partial<Look>) };
    addEventListener("storage", (it) => it.key === "look" && heard(JSON.parse(it.newValue!) as Look));
    this.prefer = (change) => {
      look = Object.fromEntries(Object.entries({ ...look, ...change }).filter(([, it]) => it != null)) as unknown as Look;
      localStorage.setItem("look", JSON.stringify(look));
    };
    return look;
  }
  prefer(_: LookChange) {}
  async fonts() {
    return { text: ["Avenir Next", "Charter", "Helvetica Neue", "Verdana"], code: ["Fira Code", "Menlo", "Monaco"] };
  }
  openSettings(page = "") {
    open(`?settings=${page}`, "settings", "width=940,height=780");
  }
  settingsChanged() {}
  quit() {}
}
