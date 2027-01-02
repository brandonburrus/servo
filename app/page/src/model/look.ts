import type { Host } from "./host";
import { followsKeys } from "./keys";
import { Store } from "./store";

/** What the owner chose for the app alone. A value that is not there is what it is by itself. */
export interface Look {
  lights: "none" | "monotone" | "rainbow";
  theme: "system" | "light" | "dark";
  /** The theme files in use, for a light and for a dark window, each with its colors, so that they are there before Servo is. */
  themes?: { light?: ChosenTheme; dark?: ChosenTheme };
  /** The families of text and of code. */
  font?: string;
  mono?: string;
  /** How large text and code are, beside what they are by themselves. */
  size?: number;
  codeSize?: number;
  /** How large everything in the windows is, beside what it is by itself. The shell zooms them. */
  zoom?: number;
  /** Where the files stand in the side panel, beside what is in them. A narrow panel has them above. */
  tree?: "left" | "right" | "above";
  /** Whether workspaces have their icons and colors. */
  icons?: boolean;
  /** How a Markdown file opens in the side panel. */
  markdown?: "formatted" | "source";
  /** Whether a notice shows the question or the command. */
  previews?: boolean;
  /** Set to `false` once the owner said no when the app offered to tell them. */
  tells?: boolean;
  /** Set once the app said that sessions go on without its window. */
  toldGoesOn?: boolean;
  /** What the app opens with. */
  opens?: "last" | "new";
  /** Whether sessions of a terminal are listed too, in the workspaces of the app. */
  terminal?: boolean;
  /** Set to `false` to have no item in the menu bar. */
  bar?: boolean;
  /** Set to `false` to have no number on the app in the Dock. */
  badge?: boolean;
  /** The shortcut that opens the quick window from any app, such as `Alt+Cmd+KeyS`. The shell checks and keeps it. */
  quick?: string;
  /** The shortcuts that the owner changed, by what they do, such as `{"new": "Cmd+KeyT"}`. `null` is none. */
  keys?: Record<string, string | null>;
  /** Set to `false` to have no browser beside sessions, for the owner and for Servo. */
  browser?: boolean;
  /** Whether the owner read who can use the microphone, once the app has it. */
  hears?: boolean;
  /** Set to `false` to have no tip in a new session. */
  tips?: boolean;
  /** Whether the files that Git ignores are listed too. */
  ignored?: boolean;
}
/** A theme by its name, and what it changes. */
export interface ChosenTheme { name: string; colors: Record<string, string> }
export type LookChange = { [Name in keyof Look]?: Look[Name] | null | undefined };

/** The points that text, and code in the panel, have by themselves. */
export const POINTS = { size: 16, codeSize: 12 } as const;

/** Where the window zooms to, one step after the other. The shell has the same ends. */
export const ZOOMS = [0.75, 0.8, 0.9, 1, 1.1, 1.25, 1.5, 1.75, 2] as const;

/** The families that come with the app, and those of macOS that have no name of their own in its list. */
export const OWN_FONT = { text: "Geist", code: "JetBrains Mono" } as const;
const SYSTEM: Record<string, string> = {
  "San Francisco": "-apple-system", "New York": "ui-serif", "SF Mono": "ui-monospace",
};
export const SYSTEM_FONTS = { text: ["New York", "San Francisco"], code: ["SF Mono"] } as const;

/** `family` for a style sheet, with one that is always there behind it. */
export const faceOf = (family: string, kind: "text" | "code") =>
  `${SYSTEM[family] ?? JSON.stringify(family)},${kind === "text" ? "system-ui,sans-serif" : "ui-monospace,monospace"}`;

/** What the root element of a window has. */
export function rootOf(look: Pick<Look, "lights" | "font" | "mono" | "size" | "codeSize" | "zoom" | "themes">, isLight: boolean) {
  const colors = look.themes?.[isLight ? "light" : "dark"]?.colors;
  return {
    className: [
      "sv", "k-twins", isLight ? "light" : "", colors ? "themed" : "",
      look.lights === "none" ? "lt-none" : look.lights === "rainbow" ? "lt-rain" : "",
    ].filter(Boolean).join(" "),
    style: {
      "--ui": faceOf(look.font ?? OWN_FONT.text, "text"),
      "--code": faceOf(look.mono ?? OWN_FONT.code, "code"),
      "--tz": look.size ?? 1, "--cz": look.codeSize ?? 1,
      "--zoom": look.zoom ?? 1, ...colors,
    },
  };
}

/** How long the last of its own changes can take to come back, in milliseconds. */
const SETTLES = 500;

/** `look` with `change` in it, where `null` takes a value out. */
function changed(look: Look, change: LookChange): Look {
  const next = { ...look, ...change } as Record<string, unknown>;
  for (const name of Object.keys(change)) if (next[name] == null) delete next[name];
  return next as unknown as Look;
}

/** How the app looks, the same in all of its windows. */
export class Looks extends Store {
  now: Look = { lights: "monotone", theme: "system" };

  /** What was changed here and isn't sent yet, and what is on its way or was a moment ago. */
  private waiting: LookChange = {};
  private sent: LookChange = {};
  private isSending = false;
  private rest: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly host: Host) {
    super();
    followsKeys(() => this.now);
  }

  /** A browser has a zoom of its own. */
  get hasZoom() {
    return !this.host.isAway;
  }

  /** It is known before anything is drawn, so nothing changes its look at the start. */
  async start() {
    this.now = await this.host.look((look) => {
      // It comes back later than a slider moves, so what was just changed here stays as it is.
      this.now = changed(look, { ...this.sent, ...this.waiting });
      this.changed();
    });
    this.changed();
  }

  /** Show `change` at once. The host keeps it and tells every window. */
  set(change: LookChange) {
    this.now = changed(this.now, change);
    this.waiting = { ...this.waiting, ...change };
    this.changed();
    if (!this.isSending) void this.send();
  }

  /** Do what `name` of the menu or its shortcut says, when it is about the zoom. */
  zoom(name: string) {
    const now = this.now.zoom ?? 1;
    const to = {
      "zoom-none": 1,
      "zoom-in": ZOOMS.find((it) => it > now) ?? now,
      "zoom-out": ZOOMS.findLast((it) => it < now) ?? now,
    }[name];
    if (to === undefined) return false;
    if (to !== now) this.set({ zoom: to === 1 ? null : to });
    return true;
  }

  /** One change at a time, with all that came together meanwhile. */
  private async send() {
    this.isSending = true;
    clearTimeout(this.rest);
    while (Object.keys(this.waiting).length) {
      const change = this.waiting;
      this.sent = { ...this.sent, ...change };
      this.waiting = {};
      await this.host.prefer(change);
    }
    this.isSending = false;
    this.rest = setTimeout(() => (this.sent = {}), SETTLES);
  }
}
