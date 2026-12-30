import type * as Servo from "servo-protocol";
import type { Host, StoreFile } from "../model/host";
import { CHOICES, CONFIGURED, MODELS, REVIEWERS, ROOTS, ROWS, SCENES, SPACES, TRUST, type Scene } from "./scene-data";

interface Asked {
  id?: string;
  name?: string;
  answer?: unknown;
}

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
    const { id, method, params } = JSON.parse(line) as { id?: number; method: string; params: Asked };
    if (id === undefined || this.scene.isSilent) return;
    queueMicrotask(() => {
      this.say({ id, result: this.answer(method, params) });
      if (method === "session.view.open") this.play();
    });
  }

  private answer(method: string, params: Asked): unknown {
    const { scene } = this;
    switch (method) {
      case "hello": return { home: "/Users/sam/.servo", user_home: "/Users/sam", protocol: 1, version: "0.0.0" } satisfies Servo.Welcome;
      case "config.app": return { bash_verbosity: "command", transcript_verbosity: "compact", permission_mode: "auto" };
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
      case "models.list": if (scene.hasNoModel) return { conversation_tokens: 0, current: "", providers: [] } satisfies Servo.ModelOffers;
      // falls through
      case "session.session.models": return MODELS;
      case "folders.open": return { root: TRUST.root } satisfies Servo.FolderRoot;
      case "folders.trust": return (params.answer ? {} : { needs: TRUST }) satisfies Servo.FolderTrust;
      case "providers.presets": return CHOICES;
      case "providers.list": return scene.isFirst || scene.hasNoModel ? { needs_setup: true, providers: [] } : CONFIGURED;
      case "providers.check":
        return { models: MODELS.providers.find((it) => it.name === params.name)?.models ?? [] } satisfies Servo.ProviderChecked;
      case "providers.set_key": return { models: [] } satisfies Servo.ProviderChecked;
      case "providers.reviewers": return REVIEWERS;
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
    if (this.scene.isFirst) return null;
    return JSON.stringify({ roots: ROOTS, sessions: ROWS.map((it) => it.id), showsTerminal: false, closed: [] });
  }
  async write() {}
  async chooseFolder() {
    return this.scene.isFirst ? TRUST.root : null;
  }
  openLink() {}
  reveal() {}
  picks(heard: (name: string) => void) {
    (window as { pick?: unknown }).pick = heard;
  }
  quit() {}
}
