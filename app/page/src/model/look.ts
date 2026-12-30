import type { Host } from "./host";
import { Store } from "./store";

/** What the owner chose for the app alone. A value that is not there is what it is by itself. */
export interface Look {
  glass: boolean;
  lights: "none" | "monotone" | "rainbow";
  theme: "system" | "light" | "dark";
  /** The families of text and of code. */
  font?: string;
  mono?: string;
  /** How large text and code are, beside what they are by themselves. */
  size?: number;
  codeSize?: number;
  /** How solid the window is, in percent. */
  solid?: number;
  /** Whether workspaces have their icons and colors. */
  icons?: boolean;
  /** How a Markdown file opens in the side panel. */
  markdown?: "formatted" | "source";
  /** Whether a notice shows the question or the command. */
  previews?: boolean;
  /** Set to `false` once the owner said no when the app offered to tell them. */
  tells?: boolean;
  /** What the app opens with. */
  opens?: "last" | "new";
}
export type LookChange = { [Name in keyof Look]?: Look[Name] | null | undefined };

export const SIZES = { Small: 0.9, Medium: 1, Large: 1.15 } as const;

/** The families that come with the app, and those of macOS that have no name of their own in its list. */
export const OWN_FONT = { text: "Geist", code: "JetBrains Mono" } as const;
const SYSTEM: Record<string, string> = {
  "San Francisco": "-apple-system", "New York": "ui-serif", "SF Mono": "ui-monospace",
};
export const SYSTEM_FONTS = { text: ["New York", "San Francisco"], code: ["SF Mono"] } as const;

/** `family` for a style sheet, with one that is always there behind it. */
export const faceOf = (family: string, kind: "text" | "code") =>
  `${SYSTEM[family] ?? JSON.stringify(family)},${kind === "text" ? "system-ui,sans-serif" : "ui-monospace,monospace"}`;

/** With glass behind it the window shows more of the desktop. */
export const solidOf = (look: Look) => look.solid ?? (look.glass ? 45 : 80);

/** What the root element of a window has. */
export function rootOf(look: Look, isLight: boolean) {
  return {
    className: [
      "sv", "k-twins", isLight ? "light" : "",
      look.lights === "none" ? "lt-none" : look.lights === "rainbow" ? "lt-rain" : "",
    ].filter(Boolean).join(" "),
    style: {
      "--ba": solidOf(look) / 100,
      "--ui": faceOf(look.font ?? OWN_FONT.text, "text"),
      "--code": faceOf(look.mono ?? OWN_FONT.code, "code"),
      "--tz": look.size ?? 1, "--cz": look.codeSize ?? 1,
    },
  };
}

/** How the app looks, the same in all of its windows. */
export class Looks extends Store {
  now: Look = { glass: false, lights: "monotone", theme: "system" };

  constructor(private readonly host: Host) {
    super();
  }

  /** It is known before anything is drawn, so nothing changes its look at the start. */
  async start() {
    this.now = await this.host.look((look) => {
      this.now = look;
      this.changed();
    });
    this.changed();
  }

  /** Show `change` at once. The host keeps it and tells every window. */
  set(change: LookChange) {
    const next = { ...this.now, ...change } as Record<string, unknown>;
    for (const name of Object.keys(change)) if (next[name] == null) delete next[name];
    this.now = next as unknown as Look;
    this.changed();
    this.host.prefer(change);
  }
}
