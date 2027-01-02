import type * as Servo from "servo-protocol";
import type { Look, Looks } from "./look";
import type { Server } from "./server";

/** The colors of a theme as the styles of the app name them. */
export type Colors = Record<string, string>;

const mix = (one: string, share: number, other: string) => `color-mix(in srgb,${one} ${share}%,${other})`;

/** What each color of `app` is in the styles. `core/src/config/theme.rs` has the same names. */
const APP: Record<string, string[]> = {
  window: ["--base", "--sheet", "--paper"], card: ["--pane", "--th-card"], raised: ["--up"], menu: ["--g1", "--base2"], selected: ["--on1"], border: ["--hair"],
  text: ["--ink"], quiet: ["--dim", "--ka", "--conf", "--dir"], accent: ["--accent"], link: ["--blue", "--doc"],
  message: ["--msg"], button: ["--btn"], button_text: ["--on"], selection: ["--sel"], warn: ["--need"], good: ["--ok"], bad: ["--bad"],
};
/** What they are when `app` doesn't say it: what the terminal has for the same. */
const ROLES: Record<string, string> = { text: "prose", quiet: "dim", accent: "accent", link: "steer", warn: "warn", bad: "alert", good: "github_open" };
/** What names an agent, in the color of the terminal. */
const AGENTS: Record<string, string> = { agent: "--agent", claude_code: "--claude", codex: "--codex" };
const CODE: Record<string, string> = {
  keyword: "--kk", string: "--ks", type: "--kt", function: "--kf", variable: "--kv", comment: "--kc", constant: "--kn", delimiter: "--kp", special: "--kx", preproc: "--kq", error: "--ke",
};
/** The parts of the window with colors of their own, and how their names begin in the styles. `look.css` says where each is. */
const PARTS = { sidebar: "--sb", panel: "--pn", field: "--fb" } as const;

/** The grounds that words of a color leave under what is hovered, chosen or set in. */
const grounds = (text: string, at = "-") => ({
  [`-${at}fill`]: mix(text, 13, "transparent"), [`-${at}fill2`]: mix(text, 19, "transparent"), [`-${at}hov`]: mix(text, 7, "transparent"),
  [`-${at}thumb`]: mix(text, 24, "transparent"), [`-${at}well`]: mix(text, 8, "transparent"),
});

/** Whether white is easier to read on `hex` than black. */
export function wantsWhite(hex: string): boolean {
  const [r, g, b] = [1, 3, 5].map((at) => {
    const it = Number.parseInt(hex.slice(at, at + 2), 16) / 255;
    return it <= 0.04045 ? it / 12.92 : ((it + 0.055) / 1.055) ** 2.4;
  }) as [number, number, number];
  return 1.05 / (0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05) >= 4.5;
}

/** The colors that `theme` changes in the app. What it leaves out stays as the app has it, or follows from what it says. */
export function colorsOf(theme: Servo.ThemeColors): Colors {
  const all: Colors = {};
  const own: Record<string, string> = { ...(theme.page ? { window: theme.page } : {}) };
  for (const [name, role] of Object.entries(ROLES)) if (theme.roles?.[role]) own[name] = theme.roles[role];
  Object.assign(own, theme.app);
  const [window, text] = [own.window, own.text ?? "var(--ink)"];
  const given = { ...own };
  if (window) {
    own.card ??= mix(window, 95, text);
    own.raised ??= mix(window, 88, text);
    own.menu ??= mix(window, 92, text);
    own.selected ??= mix(window, 81, text);
  }
  if (given.text || window) {
    Object.assign(all, grounds(text));
    own.border ??= mix(text, 10, "transparent");
    own.message ??= mix(text, 9, "transparent");
  }
  if (own.link) own.selection ??= mix(own.link, 24, "transparent");
  const button = own.button ?? own.accent;
  if (button) {
    own.button = button;
    own.button_text ??= wantsWhite(button) ? "#ffffff" : "#000000";
    all["--btnh"] = mix(button, 90, text);
  }
  if (theme.roles?.session) all["--session"] = theme.roles.session;
  for (const [role, at] of Object.entries(AGENTS)) if (theme.roles?.[role]) all[at] = theme.roles[role];
  for (const [name, color] of Object.entries(own)) for (const at of APP[name] ?? []) all[at] = color;
  for (const [name, at, or] of [["added", "--add", own.good], ["removed", "--del", own.bad]] as const)
    if (own[name] ?? or) all[at] = mix((own[name] ?? or)!, 16, "transparent");
  for (const [group, at] of Object.entries(CODE)) if (theme.code?.[group]) all[at] = theme.code[group];

  for (const [part, at] of Object.entries(PARTS)) {
    const is = (name: string) => given[`${part}.${name}`];
    const ground = is("background") ?? (part === "field" ? undefined : window && own.card);
    if (ground) all[`${at}-side`] = ground;
    for (const [name, to] of [["text", "ink"], ["quiet", "dim"], ["accent", "accent"], ["border", "hair"], ["raised", "up"], ["selected", "on1"], ["lights", "cy"]] as const)
      if (is(name)) all[`${at}-${to}`] = is(name)!;
    const words = is("text") ?? text;
    // A ground of its own needs its steps too.
    if (is("background")) {
      all[`${at}-up`] ??= mix(is("background")!, 88, words);
      all[`${at}-on1`] ??= mix(is("background")!, 81, words);
    }
    if (is("text")) {
      Object.assign(all, grounds(words, `${at.slice(1)}-`));
      all[`${at}-hair`] ??= mix(words, 10, "transparent");
    }
  }
  for (const [name, at] of [["background", "ground"], ["text", "ink"], ["numbers", "dim"]] as const) if (given[`code.${name}`]) all[`--cd-${at}`] = given[`code.${name}`]!;
  for (const [name, color] of Object.entries(given)) if (name.startsWith("terminal.")) all[`--tm-${name.slice(9).replace("_", "-")}`] = color;
  return all;
}

/** The chosen themes with the colors that `all` has for them now, or nothing when those are what they were. */
export function freshened(chosen: Look["themes"], all: Servo.ThemeColors[]): Look["themes"] | null {
  let isNew = false;
  const next = Object.fromEntries(Object.entries(chosen ?? {}).map(([side, it]) => {
    const one = all.find((each) => each.name === it.name && !each.error);
    const colors = one ? colorsOf(one) : it.colors;
    isNew ||= JSON.stringify(colors) !== JSON.stringify(it.colors);
    return [side, { name: it.name, colors }];
  }));
  return isNew ? next : null;
}
/** Read the files of the chosen themes again, which the owner may have changed in an editor. */
export async function freshens(server: Server, looks: Looks) {
  if (!looks.now.themes || server.state.is !== "ready") return;
  const all = await server.ask("themes.list", {}).catch(() => null);
  const themes = all && freshened(looks.now.themes, all.themes);
  if (themes) looks.set({ themes });
}

/** The theme files of the owner. */
export class OwnThemes {
  all: Servo.ThemeColors[] | null = null;
  folder = "";

  constructor(private readonly server: Server, private readonly changed: () => void) {}

  async read() {
    try {
      const { folder, themes } = await this.server.ask("themes.list", {});
      [this.folder, this.all] = [folder ?? "", themes];
      this.changed();
    } catch {
      // What was there stays, and the next reading may do better.
    }
  }
}
