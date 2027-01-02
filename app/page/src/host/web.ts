import type { Folders } from "../model/folders";
import type { Host, StoreFile } from "../model/host";
import type { Given } from "../model/attach";
import type { Look, LookChange } from "../model/look";
import { Problem } from "../model/server";
import { type Asked, connects, forget, keep, kept, type Kept, signsIn } from "./key";
import type { SignedIn } from "../model/browsers";
import { nameOfBrowser, pickOf } from "./browser";
import { canHave, makes, offered, type Used } from "./passkey";
import { Shared } from "./tabs";
import { viewAt } from "./view-at";

/** What Servo asks a browser for whose key is good. `away` says that it gave the same one before. */
export interface Asks {
  browser: string;
  left: number;
  away: boolean;
}
/** The same of one that has a passkey. `left` is there when the password can stand in for it, and otherwise a code can. */
export interface AsksPasskey {
  browser: string;
  passkey: string;
  challenge: string;
  left?: number;
}
/** What the owner gives for either. */
export type Gives = { password: string } | { passkey: Used } | { code: string };
type Answer = { welcome: { browser: string } } | { password: Asks } | { passkey: AsksPasskey } | { refused: Refused };
export type Refused = "password" | "passkey" | "code" | "browser" | "unreadable" | "failed" | "full";

/** How long to wait before each try to reach Servo again. The last one goes on. */
const WAITS = [0, 1000, 2000, 5000, 10_000];
/** A try that hangs is given up. */
const HANGS = 5000;
/** A connection that held for so long was a good one, so the next is tried at once. */
const HOLDS = 10_000;
/**
 * How often to say something empty. Servo takes a page for gone after 30 seconds without a word, and
 * over a slow line its question waits behind all that it sends.
 */
const SAYS = 10_000;
/** The most that goes in one message. */
const PART = 1024 * 1024;
const LOOK: Look = { lights: "monotone", theme: "system" };

/** Wait `ms`, or until the page is shown again. */
function untilShown(ms: number): Promise<void> {
  return new Promise((done) => {
    const over = () => {
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", shows);
      done();
    };
    const shows = () => document.visibilityState === "visible" && over();
    const timer = setTimeout(over, ms);
    document.addEventListener("visibilitychange", shows);
  });
}

/** Servo let this page in, or why not. */
export class Out extends Error {
  constructor(readonly why: Refused | "away") {
    super(why);
  }
}

/** A browser, which reaches Servo through `servo web` on a connection that it signs. */
export class WebHost implements Host {
  readonly isAway = true;
  readonly frame = "/frame.html";
  readonly live = /^(127\.0\.0\.1|localhost|\[::1\])$/.test(location.hostname) ? (port: number) => `/live.html?port=${port}` : undefined;
  readonly view = viewAt("/view.html");
  readonly triesAgain = true;
  /** How often it was tried since a connection held, and when the last one began. */
  private tried = 0;
  private reachedAt = 0;
  /** Asks the owner for a folder of the computer that Servo runs on. */
  folders: Folders | null = null;

  /** Asks the owner for the access password or the passkey. Without it, a page that needs one starts over. */
  asks: ((it: Asks | AsksPasskey, isNew: boolean) => Promise<Gives>) | null = null;
  /** The code of the link that the page was opened with, until it is used. */
  code: string | null = null;
  /** Shows the settings over the page. */
  settles: ((page: string) => void) | null = null;

  private readonly address = location.origin;
  private known: Kept | undefined;
  /** Whether it signed in with a code since the page was opened. */
  private isNew = false;
  /** The connection that signing in made, until `start` takes it. */
  private ready: WebSocket | null = null;
  private socket: WebSocket | null = null;
  readonly shared = new Shared(localStorage);
  private readonly told = new BroadcastChannel("servo");
  /** Ends what listens to the window, as the settings close while the page goes on. */
  private readonly stops = new AbortController();

  constructor(private readonly isSettings = false) {}

  /** The settings have a `servo rpc` of their own, so also a connection. */
  forSettings() {
    const it = new WebHost(true);
    it.known = this.known;
    it.folders = this.folders;
    return it;
  }

  /**
   * Take what this browser is known by, or use the code of the link. It answers whether it is in, and
   * a page has to ask for a code otherwise.
   */
  async enter(): Promise<{ isIn: boolean; hadLink: boolean }> {
    const code = codeIn(location.hash) ?? this.code;
    this.code = code;
    // Neither the history nor a picture of the window should have it.
    if (location.hash) history.replaceState(null, "", location.pathname + location.search);
    this.known = await kept();
    if (this.known) {
      try {
        this.ready = await this.reach();
        return { isIn: true, hadLink: !!code };
      } catch (error) {
        if (!(error instanceof Out) || error.why !== "browser") throw error;
      }
    }
    if (!code) return { isIn: false, hadLink: false };
    try {
      await this.signIn(code);
      return { isIn: true, hadLink: true };
    } catch (error) {
      if (!(error instanceof Out) || error.why !== "code") throw error;
      return { isIn: false, hadLink: true };
    }
  }

  async signIn(code: string) {
    this.isNew = true;
    let key: CryptoKey | undefined;
    let servo = "";
    this.ready = await this.greet(async (asked) => {
      const made = await signsIn(asked, this.address, code, nameOfBrowser(navigator.userAgent));
      ({ key } = made);
      ({ servo } = asked);
      return made.says;
    }, async (browser) => {
      // The code is used up, so this also counts when the owner leaves without the password.
      this.known = { browser, servo, key: key! };
      this.code = null;
      offered(false);
      await keep(this.known);
    });
  }

  private reach(path?: string) {
    const known = this.known!;
    return this.greet(async (asked) => {
      // It signs for no other Servo, which could pass the signature on.
      if (asked.servo !== known.servo) throw new Out("browser");
      return connects(asked, this.address, known);
    }, async () => {}, path);
  }

  /** This browser is a new one from now on. */
  async forgets() {
    this.known = undefined;
    await forget();
  }

  /** What the settings show of the browsers that are signed in. */
  readonly browsers = {
    list: () => this.tell<SignedIn>({ do: "list" }),
    link: async () => (await this.tell<{ link: string }>({ do: "link" })).link,
    forget: (browser: string) => this.tell<SignedIn>({ do: "forget", browser }),
    ...(canHave() ? {
      passkey: {
        add: () => this.asking(async (ask) => {
          const { passkey } = await ask<{ passkey: { browser: string; challenge: string } }>({ do: "passkey" });
          const now = await ask<SignedIn>({ do: "keep-passkey", passkey: await makes(passkey, nameOfBrowser(navigator.userAgent)) });
          offered(true);
          return now;
        }),
        drop: () => this.tell<SignedIn>({ do: "drop-passkey" }),
      },
    } : {}),
  };
  private tell = <T>(what: object) => this.asking((ask) => ask<T>(what));
  /** Ask one thing after the other on one connection. */
  private async asking<T>(does: (ask: <A>(what: object) => Promise<A>) => Promise<T>): Promise<T> {
    const socket = await this.reach("/browsers");
    try {
      return await does(async <A>(what: object) => {
        const said = await new Promise<string>((done, fail) => {
          socket.onmessage = ({ data }) => done(data as string);
          socket.onclose = () => fail(Problem.gone());
          // One that ended while the owner made a passkey says so no more.
          if (socket.readyState === WebSocket.OPEN) socket.send(JSON.stringify(what));
          else fail(Problem.gone());
        });
        const answer = JSON.parse(said) as A & { failed?: string };
        if (answer.failed) throw new Problem(answer.failed);
        return answer;
      });
    } finally {
      socket.onclose = null;
      socket.close();
    }
  }

  /** Open a connection, answer what it asks, and wait to be let in. */
  private greet(answer: (asked: Asked) => Promise<object>, named: (browser: string) => Promise<unknown>, path = "/connect"): Promise<WebSocket> {
    return new Promise((done, fail) => {
      const socket = new WebSocket(`${this.address.replace(/^http/, "ws")}${path}`);
      socket.binaryType = "arraybuffer";
      const fails = (error: unknown) => {
        clearTimeout(hangs);
        socket.onmessage = socket.onclose = null;
        socket.close();
        fail(error);
      };
      let hangs = setTimeout(() => fails(new Out("away")), HANGS);
      let asked: Asked | null = null;
      let isNamed = false;
      /** Whether a code was given in place of the passkey. Servo takes that away with it, so this browser is offered another. */
      let hasGone = false;
      const isKnown = async (browser: string) => {
        if (isNamed) return;
        isNamed = true;
        await named(browser);
      };
      socket.onclose = () => fails(new Out("away"));
      socket.onmessage = ({ data }) => {
        const said = JSON.parse(data as string) as Asked | Answer;
        if (!asked) {
          asked = said as Asked;
          void (async () => socket.send(JSON.stringify(await answer(asked))))().catch(fails);
        } else if ("welcome" in said) {
          clearTimeout(hangs);
          // What comes before the next one listens would be lost, and nothing does before it is asked.
          socket.onmessage = null;
          if (hasGone) offered(false);
          void isKnown(said.welcome.browser).then(() => {
            socket.onclose = null;
            done(socket);
          }, fails);
        } else if ("password" in said || "passkey" in said) {
          const wants = "password" in said ? said.password : said.passkey;
          clearTimeout(hangs);
          const { asks } = this;
          // What the page shows is not for whoever sits here now, so it goes before they are asked.
          if (!asks) return location.reload();
          // Servo doesn't wait forever.
          socket.onclose = () => location.reload();
          void (async () => {
            await isKnown(wants.browser);
            const gives = await asks(wants, this.isNew);
            hangs = setTimeout(() => fails(new Out("away")), HANGS);
            socket.send(JSON.stringify(gives));
            if ("code" in gives) {
              this.code = null;
              hasGone = true;
            }
          })().catch(fails);
        } else fails(new Out((said as { refused: Refused }).refused));
      };
    });
  }

  async start(heard: (lines: string[]) => void, over: (said: string) => void) {
    let socket = this.ready;
    this.ready = null;
    if (Date.now() - this.reachedAt > HOLDS) this.tried = 0;
    for (; !socket || socket.readyState !== WebSocket.OPEN; this.tried += 1) {
      await untilShown(WAITS[Math.min(this.tried, WAITS.length - 1)]!);
      try {
        socket = await this.reach();
      } catch (error) {
        if (!(error instanceof Out)) throw error;
        if (error.why === "browser") {
          // It was signed out, so what this page still shows is not for whoever sits here now.
          await forget();
          location.reload();
          return new Promise<void>(() => {});
        }
        if (error.why === "full") throw new Problem("Too many pages are open", "Close Servo in another tab, then try again.");
      }
    }
    this.socket = socket;
    this.reachedAt = Date.now();
    const decoder = new TextDecoder();
    let rest = "";
    socket.onmessage = ({ data }) => {
      const lines = (rest + (typeof data === "string" ? data : decoder.decode(data as ArrayBuffer, { stream: true }))).split("\n");
      rest = lines.pop()!;
      if (lines.length) heard(lines);
    };
    const on = socket;
    const says = setInterval(() => on.send(""), SAYS);
    socket.onclose = () => {
      clearInterval(says);
      over("");
    };
  }
  send(line: string) {
    // When it can't be sent, the connection has ended, and `over` says so.
    if (this.socket?.readyState !== WebSocket.OPEN) return;
    const text = `${line}\n`;
    if (text.length * 3 <= PART) return this.socket.send(text);
    const bytes = new TextEncoder().encode(text);
    for (let at = 0; at < bytes.length; at += PART) this.socket.send(bytes.subarray(at, at + PART));
  }
  async close() {
    this.stops.abort();
    this.told.close();
    // What was sent goes first by itself.
    this.socket?.close();
  }
  kill() {
    this.socket?.close();
  }

  // What the app keeps is kept in this browser, for all of its tabs.
  async read(name: StoreFile) {
    return this.shared.read(`servo.${name}`);
  }
  async write(name: StoreFile, text: string) {
    this.shared.write(`servo.${name}`, text);
  }
  async look(heard: (look: Look) => void) {
    window.addEventListener("storage", (it) => {
      if (it.key === "servo.look") heard(this.looks());
    });
    this.hearLook = heard;
    return this.looks();
  }
  private hearLook: (look: Look) => void = () => {};
  private looks(): Look {
    let own: Partial<Look> = {};
    try {
      own = JSON.parse(localStorage.getItem("servo.look") ?? "{}") as Partial<Look>;
    } catch {
      // It is as it is by itself then.
    }
    // The browser has its own zoom.
    const { zoom: _, ...look } = { ...LOOK, ...own };
    return look;
  }
  async prefer(change: LookChange) {
    const next: Record<string, unknown> = { ...this.looks(), ...change };
    for (const name of Object.keys(next)) if (next[name] == null) delete next[name];
    localStorage.setItem("servo.look", JSON.stringify(next));
    this.hearLook(this.looks());
  }

  async chooseFolder() {
    return (await this.folders?.ask()) ?? null;
  }
  async chooseSave(name: string) {
    const folder = await this.folders?.ask("Save");
    return folder ? `${folder === "/" ? "" : folder}/${name}` : null;
  }
  // Servo refuses to write over a file, and nothing in a browser lets the owner choose one to replace.
  async saved(out: string) {
    return out;
  }
  chooseFiles() {
    return new Promise<Given[]>((done) => {
      const field = Object.assign(document.createElement("input"), { type: "file", multiple: true });
      field.onchange = () => void givenOf(field.files!).then(done);
      field.oncancel = () => done([]);
      field.click();
    });
  }
  async copiedFiles() {
    return [];
  }
  drops(heard: (files: Given[]) => void, over: (isOver: boolean) => void) {
    const stops = new AbortController();
    const hasFiles = (it: DragEvent) => !!it.dataTransfer?.types.includes("Files");
    const on = (name: "dragover" | "dragleave" | "drop", does: (it: DragEvent) => void) =>
      window.addEventListener(name, (it) => {
        if (!hasFiles(it)) return;
        // The browser would open the file in place of the page.
        it.preventDefault();
        does(it);
      }, { signal: stops.signal });
    on("dragover", () => over(true));
    on("dragleave", (it) => it.relatedTarget === null && over(false));
    on("drop", (it) => {
      over(false);
      void givenOf(it.dataTransfer!.files).then(heard);
    });
    return () => stops.abort();
  }

  openLink(url: string) {
    if (/^(https?|mailto):/i.test(url)) window.open(url, "_blank", "noopener,noreferrer");
  }
  picks(heard: (name: string) => void) {
    const isMac = /Mac|iPhone|iPad/.test(navigator.userAgent);
    const { signal } = this.stops;
    if (!this.isSettings)
      window.addEventListener("keydown", (it) => {
        const name = pickOf(it, isMac);
        // The page under the settings has none of the keys, and the browser's own settings stay closed.
        if (!name || (hasSettings() && name !== "settings")) return;
        it.preventDefault();
        it.stopPropagation();
        if (name === "settings") this.openSettings();
        else heard(name);
      }, { capture: true, signal });
    window.addEventListener("focus", () => heard("active"), { signal });
    if (!this.isSettings) window.addEventListener(WRITES, (it) => heard(`write ${(it as CustomEvent<string>).detail}`), { signal });
    // For the page this is what the app's shell says after a change, and the settings only read again.
    this.told.onmessage = () => heard(this.isSettings ? "active" : "settings");
  }
  writeMessage(text: string) {
    window.dispatchEvent(new CustomEvent(WRITES, { detail: text }));
  }
  settingsChanged() {
    this.told.postMessage("settings");
  }
  openSettings(page = "") {
    if (!hasSettings()) this.settles?.(page);
  }
  fronts(heard: (isFront: boolean) => void) {
    const { signal } = this.stops;
    window.addEventListener("focus", () => heard(true), { signal });
    window.addEventListener("blur", () => heard(false), { signal });
    heard(document.hasFocus());
  }
  async fonts() {
    return { text: [], code: [] };
  }
  /** Notices come with the push service later. */
  async notifying() {
    return null;
  }
  async allowNotices() {
    return null;
  }

  // What only an app on the same computer can do.
  fills() {}
  reveal() {}
  edit() {}
  noticeSettings() {}
  notify() {}
  withdraw() {}
  acted() {}
  drawn() {}
  show() {
    window.focus();
  }
  quit() {}
}

/** The page of the settings that the address names, or `null` when they are not open. */
/** The settings ask with this for words in the message field. */
export const WRITES = "servo-writes";
export const settingsPage = () => new URLSearchParams(location.search).get("settings");
const hasSettings = () => settingsPage() !== null;

const codeIn = (hash: string) => {
  const code = hash.slice(1);
  return code.replace(/[^0-9a-z]/gi, "").length === 12 ? code : null;
};

const givenOf = (files: FileList): Promise<Given[]> =>
  Promise.all([...files].map(async (it) => ({ name: it.name, bytes: new Uint8Array(await it.arrayBuffer()) })));
