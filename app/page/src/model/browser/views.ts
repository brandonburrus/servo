import type * as Servo from "servo-protocol";
import { Problem, type Server } from "../server";
import type { Wire } from "./cdp";

/** Where a view is in the window, from its top left. */
export interface Placed {
  x: number;
  y: number;
  width: number;
  height: number;
  is_shown: boolean;
}

/** A page wants to give the owner a file. Nothing is kept of it before somebody says so. */
export interface Wanted {
  /** Chromium's number for it, which no other view has. */
  id: number;
  name: string;
  address: string;
  size: number | null;
}
/** How far that is. */
export interface Progress {
  id: number;
  got: number;
  size: number | null;
  is: "loading" | "done" | "stopped";
  /** What it is called in the folder that Chromium writes into. */
  file: string;
}

/** What the app hears of its views, each by its name. */
export type Told =
  | { opened: { tab: string } }
  | { said: { tab: string; message: string } }
  | { touched: { tab: string } }
  | { wants: { tab: string; address: string; by_click: boolean } }
  | { crashed: { tab: string } }
  | { gives: { tab: string } & Wanted }
  | { writes: { tab: string } & Progress }
  | { closed: { tab: string } }
  | { failed: { tab: string; why: string } };

/** The Chromium of the app, whose views lie over the page. */
export interface Chromium {
  /** A first tab is likely to come. Nothing starts yet. */
  nears(): void;
  start(proxy: { address: string }, heard: (told: Told) => void): Promise<void>;
  open(open: { tab: string; address: string; profile: string; password: string; place: Placed }): Promise<void>;
  send(tab: string, messages: string[]): void;
  place(tab: string, place: Placed): void;
  close(tab: string): void;
  /** Have a file that a page gives, or stop it. */
  take(tab: string, id: number, isTaken: boolean): void;
}

/** What a view tells of itself beside its developer protocol. */
export interface Watcher {
  touched(): void;
  /** `isByClick` says that somebody clicked or typed in the page for it. */
  wants(address: string, isByClick: boolean): void;
  crashed(): void;
  /** Chromium closed the view by itself, so it is gone. */
  closed(): void;
  gives(file: Wanted): void;
  writes(file: Progress): void;
}

interface View {
  heard: Set<(message: string) => void>;
  watcher: Watcher;
  opened: () => void;
  failed: (error: Error) => void;
}

const NOWHERE: Placed = { x: 0, y: 0, width: 800, height: 600, is_shown: false };

/** Every view of the app's Chromium, and the proxy that each of them goes through. */
export class Views {
  private views = new Map<string, View>();
  private last = 0;
  /** Chromium keeps the address of the proxy that it was started with. */
  private address: string | null = null;
  private starting: Promise<void> | null = null;
  /** What each session needs of the profile that the sessions of its project share. */
  private needs = new Map<string, Map<object, Servo.AdmitBrowser>>();

  constructor(private readonly chromium: Chromium, private readonly server: () => Server) {}

  /** The owner looks at the browser, where a tab may not be open yet. */
  nears() {
    if (!this.starting) this.chromium.nears();
  }

  /** Let `asked` through the proxy. `of` is who needs it, for as long as it is not [let go](letGo). */
  async admit(of: object, asked: Servo.AdmitBrowser): Promise<Servo.BrowserAdmitted> {
    let whole = asked;
    if (!asked.server) {
      const all = this.needs.get(asked.project) ?? new Map<object, Servo.AdmitBrowser>();
      this.needs.set(asked.project, all.set(of, asked));
      const every = (pick: (it: Servo.AdmitBrowser) => string[] | undefined) => [...new Set([...all.values()].flatMap((it) => pick(it) ?? []))];
      whole = { ...asked, allow: every((it) => it.allow), deny: every((it) => it.deny) };
    }
    const admitted = await this.server().ask("browser.proxy", { ...whole, ...(this.address ? { address: this.address } : {}) });
    this.address ??= admitted.address;
    return admitted;
  }
  letGo(of: object) {
    for (const all of this.needs.values()) all.delete(of);
  }

  /** Open a view with nothing in it. */
  async open(admitted: Servo.BrowserAdmitted, watcher: Watcher): Promise<{ view: string; wire: Wire }> {
    this.starting ??= this.chromium.start({ address: admitted.address }, (it) => this.hears(it)).catch((error: unknown) => {
      this.starting = null;
      throw Problem.of(error);
    });
    await this.starting;
    const view = `v${(this.last += 1)}`;
    const heard = new Set<(message: string) => void>();
    const { profile, password } = admitted;
    await new Promise<void>((opened, failed) => {
      this.views.set(view, { heard, watcher, opened, failed });
      this.chromium.open({ tab: view, address: "about:blank", profile, password, place: NOWHERE }).catch(failed);
    }).catch((error: unknown) => {
      this.views.delete(view);
      throw Problem.of(error);
    });
    // What is sent in one go stays in its order.
    let waiting: string[] = [];
    const wire: Wire = {
      send: (message) => {
        if (waiting.push(message) > 1) return;
        queueMicrotask(() => {
          this.chromium.send(view, waiting);
          waiting = [];
        });
      },
      hear: (listener) => {
        heard.add(listener);
        return () => heard.delete(listener);
      },
    };
    return { view, wire };
  }

  place(view: string, place: Placed) {
    if (this.views.has(view)) this.chromium.place(view, place);
  }
  take(view: string, id: number, isTaken: boolean) {
    if (this.views.has(view)) this.chromium.take(view, id, isTaken);
  }
  close(view: string) {
    if (this.views.delete(view)) this.chromium.close(view);
  }

  private hears(told: Told) {
    const [[kind, it]] = Object.entries(told) as [[string, { tab: string; message: string; address: string; by_click: boolean; why: string } & Wanted & Progress]];
    const view = this.views.get(it.tab);
    if (!view) return;
    switch (kind) {
      case "opened": return view.opened();
      case "said":
        for (const listener of view.heard) listener(it.message);
        return;
      case "touched": return view.watcher.touched();
      case "wants": return view.watcher.wants(it.address, it.by_click);
      case "crashed": return view.watcher.crashed();
      case "gives": return view.watcher.gives(it);
      case "writes": return view.watcher.writes(it);
      case "failed": return view.failed(new Problem(it.why));
      case "closed":
        this.views.delete(it.tab);
        view.failed(new Problem("The browser closed the tab."));
        return view.watcher.closed();
      default:
    }
  }
}
