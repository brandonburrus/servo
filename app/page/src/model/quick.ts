import { Conversation } from "./conversation";
import type { Desk } from "./desk";
import type { Place } from "./place";
import { short, spelled } from "./seen";
import { Problem } from "./server";
import { CHATS, type Item } from "./sidebar";
import { COMMAND, isShell } from "./typed";
import type { Forgets, Forgot } from "./browser/profiles";
import { told } from "./words";

/**
 * The menu bar and the quick window are a page of their own, which holds nothing but what is typed there. This says
 * to it which sessions there are, and does what the owner asks for in it. The two talk through the shell.
 */

/** What the panel shows: the quick window, or the menu of the item in the menu bar. */
export type Shows = "quick" | "menu";

/** Where a message goes: to a session, or into a new one of the workspace `root`. */
export interface Target {
  session: string | null;
  root: string;
  name: string;
  icon: string | null;
  color: string | null;
}
export interface QuickRow extends Target {
  session: string;
  state: "needsYou" | "working";
  /** What it asks. */
  line: string | null;
  since: number;
}
export interface Known {
  needs: QuickRow[];
  works: QuickRow[];
  /** A new session in each workspace and in the chats, with the one used last at the front. */
  fresh: Target[];
}
/** What the owner brings from another app: a folder, or text that is selected there. */
export type Brought = { folder: string } | { text: Quote };
export interface Quote {
  text: string;
  /** The app that it is from. */
  from: string | null;
}
/** The same, as the quick window shows it. */
export interface Offer {
  quote?: Quote;
  to?: Target;
  /** The folder, when it is new here and Servo will ask whether to trust it. */
  asksFor?: string;
}
/** Why a message did not go, and what the button beside that says, which leads to the window. */
export interface Refusal {
  text: string;
  act: string;
  /** The window has the message, and sends it once the owner has answered there. */
  goes?: boolean;
}

/** What the page of the panel says to that of the window. `n` counts the messages. */
export type Asked =
  | { is: "asks" }
  | { is: "send"; n: number; text: string; to: Target; opens: boolean; quote?: Quote }
  /** Show the window: with what is in the way of the message `n`, with a session, or as it is. */
  | { is: "open"; session?: string | null; n?: number }
  /** The owner goes on without what was in the way. */
  | { is: "drops" }
  | { is: "new" }
  /** Quit, which the window asks about while sessions work. */
  | { is: "quits" };
export type Told = { is: "known"; known: Known } | { is: "offers"; offer: Offer } | { is: "sent"; n: number } | { is: "refused"; n: number; why: Refusal };

/** What the shell does for the menu bar and the panel. */
export interface PanelHost {
  /** Say something to the page of the other window. */
  tell(said: Asked | Told | Forgets | Forgot): void | Promise<void>;
  told(heard: (said: unknown) => void): void;
  /** What the item in the menu bar shows. */
  bar(needs: number, isWorking: boolean): void;
  /** Hear that the panel opened, with what it shows, or that it is to close. It hears that once this has settled. */
  opens(heard: (what: Shows | null) => void): Promise<void>;
  /** Hear that something was brought from another app, which `brought` then gives once. */
  brings(heard: () => void): void;
  brought(): Promise<Brought | null>;
  /** Glass under a part of the page, or none. */
  ground(part: { x: number; y: number; width: number; height: number; corner: number } | null): void;
  /** Open the quick window. */
  open(): void;
  /** The page shows nothing any more, or nothing yet. Before it said so once, the panel doesn't open. */
  hide(): void;
  /** Whether the owner presses the keys of a new shortcut. */
  records(is: boolean): void;
  /** Keep the shortcut `key`, such as `Alt+Cmd+KeyS`. The answer says why it can't be that one. */
  takeKey(key: string | null): Promise<KeyRefusal | null>;
}
export type KeyRefusal = "bare" | "system" | "apps" | "other";

/** How long what changes at once is gathered, in milliseconds. */
const GATHERS = 50;

export class Quick {
  private known = "";
  private bar = "";
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** What waits for an answer that only the window can take, and the message that it is. */
  private held: { it: Conversation; n: number } | null = null;

  /** What was brought, for a panel whose page was not there yet. */
  private offer: Offer | null = null;
  private hasAsked = false;
  /** Counts what was brought, since only the last of it counts. */
  private brought = 0;

  constructor(private readonly desk: Desk, private readonly place: Place, private readonly panel: PanelHost) {}

  start() {
    this.panel.told((it) => this.hears(it as Asked));
    this.desk.subscribe(() => (this.timer ??= setTimeout(() => this.look(), GATHERS)));
    this.panel.brings(() => void this.takes());
    this.look();
    void this.takes();
  }

  /** Open the quick window with what the owner brought from another app. */
  private async takes() {
    const { desk, panel } = this;
    const it = await panel.brought().catch(() => null);
    if (!it) return;
    const n = (this.brought += 1);
    await desk.loaded();
    // The first start asks for a folder, and this one is the answer.
    if (desk.first && "folder" in it) {
      desk.hands([it.folder]);
      return desk.host.show();
    }
    try {
      const offer = "text" in it ? { quote: it.text } : await this.offerOf(it.folder);
      if (n !== this.brought) return;
      if (!this.hasAsked) this.offer = offer;
      // It is there before the window opens.
      await panel.tell({ is: "offers", offer });
      panel.open();
    } catch (error) {
      desk.manage.fails(error);
      desk.host.show();
    }
  }

  /** The folder is only the app's once something is sent to it. */
  private async offerOf(folder: string): Promise<Offer> {
    const { desk } = this;
    const { root } = await desk.server.again("folders.open", { path: folder });
    const { icon, color, name } = desk.space(root);
    const to = { session: null, root, name, icon: icon ?? null, color: color ?? null };
    if (desk.lists.groups.some((it) => it.root === root)) return { to };
    const { needs } = await desk.server.again("folders.trust", { path: root });
    return needs ? { to, asksFor: short(root) } : { to };
  }

  private look() {
    this.timer = null;
    const known = knownOf(this.desk);
    const bar = `${known.needs.length} ${known.works.length > 0}`;
    if (bar !== this.bar) this.panel.bar(known.needs.length, known.works.length > 0);
    this.bar = bar;
    const said = JSON.stringify(known);
    if (said !== this.known) this.panel.tell({ is: "known", known });
    this.known = said;
  }

  private hears(it: Asked): void {
    const { desk, place } = this;
    switch (it.is) {
      case "asks":
        void this.panel.tell({ is: "known", known: knownOf(desk) });
        this.hasAsked = true;
        if (this.offer) void this.panel.tell({ is: "offers", offer: this.offer });
        this.offer = null;
        return;
      case "send": return void this.sends(it);
      case "drops": return this.drops();
      case "open": {
        const held = this.held?.n === it.n ? this.held?.it : null;
        this.held = null;
        if (held) {
          void this.joins(held.root);
          place.shows(held);
        } else if (it.session && desk.item(it.session)) place.open(it.session);
        return desk.host.show();
      }
      case "quits":
        if (desk.working.length) desk.host.show();
        return place.quits();
      case "new":
        place.newHere();
        return desk.host.show();
    }
  }

  /** A folder that was brought is the app's from now on. */
  private async joins(root: string) {
    const { desk } = this;
    if (root !== CHATS && !desk.lists.groups.some((it) => it.root === root)) await desk.add(root).catch((error: unknown) => desk.manage.fails(error));
  }

  private drops() {
    this.held?.it.forget();
    this.held = null;
  }

  private async sends({ n, text, to, opens, quote }: Extract<Asked, { is: "send" }>) {
    this.drops();
    const why = await this.send(n, text, to, opens, quote).catch((error: unknown): Refusal => {
      const problem = Problem.of(error);
      return { text: told(problem), act: "Open Servo" };
    });
    this.panel.tell(why ? { is: "refused", n, why } : { is: "sent", n });
  }

  private async send(n: number, text: string, to: Target, opens: boolean, quote?: Quote): Promise<Refusal | null> {
    const { desk, place } = this;
    const { state } = desk.server;
    if (state.is === "failed") return { text: `${state.problem.message}. Your text stays here.`, act: "Open Servo" };
    if (desk.first) return { text: "Servo isn’t set up yet. Your text stays here.", act: "Set it up" };
    if (isShell(text) || COMMAND.test(text)) return { text: "Commands run in the window of a session.", act: "Open Servo" };
    if (to.session && desk.item(to.session)?.state === "needsYou") return WAITS;
    const it = to.session ? desk.conversation(to.session) : Conversation.begun(to.root, to.root === CHATS ? "" : to.root, null, desk);
    if (!it) return { text: "This session is not there any more.", act: "Open Servo" };
    if (it.stage.is === "needs") return WAITS;
    await it.reply(text, quote && [{ from: sourceOf(quote.from), text: quote.text }]);
    // Read anew, since sending changes it.
    const { stage } = it as { stage: Conversation["stage"] };
    if (stage.is === "needs") {
      this.held = { it, n };
      const { kind } = stage.need;
      return {
        text: `${kind === "trust" ? `Servo doesn’t trust ${desk.nameOf(it.root)} yet` : kind === "provider" ? "Servo has no model yet" : "Servo asks something first"}. Your text stays here.`,
        act: kind === "provider" ? "Set it up" : "Look at it", goes: true,
      };
    }
    if (!to.session) await this.joins(to.root);
    if (opens) {
      place.shows(it);
      desk.host.show();
    }
    return null;
  }
}

/** The app's name as Servo takes one for where text came from: at most 40 plain letters, digits and a few signs. */
export function sourceOf(app: string | null): string {
  const plain = (app ?? "").normalize("NFKD").replace(/\p{M}/gu, "").replace(/[^A-Za-z0-9._/#:-]+/g, "-").slice(0, 40).replace(/^-+|-+$/g, "");
  return plain || "another-app";
}

export const WAITS: Refusal = { text: "This session waits for you. Answer that in the window first.", act: "Open" };

/** The sessions that need the owner or work, and the workspaces. */
export function knownOf(desk: Pick<Desk, "items" | "space" | "lists" | "own">): Known {
  const items = desk.items();
  const lookOf = (root: string) => {
    const { icon, color } = desk.space(root);
    return { root, icon: icon ?? null, color: color ?? null };
  };
  const rowOf = (it: Item): QuickRow => ({
    ...lookOf(it.root), session: it.id, name: it.name, state: it.state as QuickRow["state"],
    line: it.state === "needsYou" && it.line ? spelled(it.line) : null, since: it.since ?? it.used,
  });
  const roots = desk.lists.groups.filter((it) => !it.isMissing).map((it) => it.root);
  // Before the first start is over there is neither.
  if (roots.length || desk.own.chats) roots.push(CHATS);
  const last = items.find((it) => roots.includes(it.root))?.root;
  const ordered = last ? [last, ...roots.filter((it) => it !== last)] : roots;
  return {
    needs: items.filter((it) => it.state === "needsYou").map(rowOf),
    works: items.filter((it) => it.state === "working").map(rowOf),
    fresh: ordered.map((root) => ({ ...lookOf(root), session: null, name: desk.space(root).name })),
  };
}

// The shortcut

const HELD: [name: string, symbol: string, of: (it: Pressed) => boolean][] = [
  ["Ctrl", "⌃", (it) => it.ctrlKey], ["Alt", "⌥", (it) => it.altKey], ["Shift", "⇧", (it) => it.shiftKey], ["Cmd", "⌘", (it) => it.metaKey],
];
type Pressed = Pick<KeyboardEvent, "ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "code">;
const KEYS: Record<string, string> = {
  ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Enter: "↩", Escape: "⎋", Tab: "⇥", Backspace: "⌫",
  Minus: "-", Equal: "=", Comma: ",", Period: ".", Slash: "/", Backslash: "\\", Semicolon: ";", Quote: "'", Backquote: "`",
  BracketLeft: "[", BracketRight: "]",
};

/** The shortcut that the owner pressed, or `null` while they only hold keys such as `⌘`. */
export function keyOf(it: Pressed): string | null {
  if (/^(Control|Alt|Shift|Meta|Fn|CapsLock)/.test(it.code) || !it.code) return null;
  return [...HELD.filter(([, , of]) => of(it)).map(([name]) => name), it.code].join("+");
}
/** `key` with the symbols of Apple, in its order. */
export function drawnKey(key: string): string {
  const parts = key.split("+");
  const code = parts.pop()!;
  return HELD.filter(([name]) => parts.includes(name)).map(([, symbol]) => symbol).join("") + (KEYS[code] ?? code.replace(/^(Key|Digit)/, ""));
}
export const KEY_HINT = "Choose a shortcut that no other app of yours uses.";
export function whyNot(refusal: KeyRefusal, key: string): string {
  const drawn = drawnKey(key);
  switch (refusal) {
    case "bare": return "Add ⌃, ⌥ or ⌘ to it.";
    case "system": return `macOS already uses ${drawn}. Try another.`;
    case "apps": return `Other apps use ${drawn} themselves. Try one with two of ⌃, ⌥ and ⌘.`;
    case "other": return `macOS did not take ${drawn}. Try another.`;
  }
}
