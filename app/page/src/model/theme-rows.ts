import type { Look, LookChange } from "./look";
import type { Group, Row } from "./pages";
import { short, spelled } from "./seen";
import type { Settings } from "./settings";
import { colorsOf } from "./themes";
import { capital, sentence } from "./words";
import { SHOW_FILE } from "./system";

const SERVO = "servo";
/** What a theme is called in the app. Those that are built in have the name of their side in it. */
const called = (name: string) => (/^(dark|light)-high-contrast$/.test(name) ? "High contrast" : capital(spelled(name).replaceAll("-", " ")));

/** Which theme the app has in light and in dark, and where the files for more are. */
export function themeRows(it: Settings, look: Look, prefer: (change: LookChange) => void): Group[] {
  const all = it.themes.all ?? [];
  const row = (side: "light" | "dark"): Row => {
    const now = look.themes?.[side];
    const fits = all.filter((one) => !!one.light === (side === "light") && !one.error);
    return {
      id: `theme ${side}`, label: side === "light" ? "In light mode" : "In dark mode",
      control: {
        is: "menu", at: now?.name ?? SERVO,
        choices: [
          { id: SERVO, name: "Servo" }, ...fits.filter((one) => !one.path).map((one) => ({ id: one.name, name: called(one.name) })),
          ...fits.filter((one) => one.path).map((one) => ({ id: one.name, name: called(one.name), group: "Your themes" })),
          ...(now && !fits.some((one) => one.name === now.name) ? [{ id: now.name, name: called(now.name) }] : []),
        ],
        set: (name) => {
          const one = fits.find((each) => each.name === name);
          const { [side]: _, ...other } = look.themes ?? {};
          const next = one ? { ...other, [side]: { name, colors: colorsOf(one) } } : other;
          prefer({ themes: Object.keys(next).length ? next : null });
        },
      },
    };
  };
  return [{
    name: "Colors", rows: [
      row("light"), row("dark"),
      ...all.filter((one) => one.error).map((one): Row => ({
        id: `theme file ${one.name}`, label: `${spelled(one.name)}.json can’t be used`, help: sentence(spelled(one.error!)), icon: "triangle-alert", isWarning: true,
        ...(it.host.isAway ? {} : { act: { name: SHOW_FILE, run: () => it.host.reveal(one.path!) } }),
      })),
      ...(it.themes.folder ? [{
        id: "themes", label: "Your theme files", help: `In ${spelled(short(it.themes.folder))}, the same ones that the terminal uses`,
        ...(it.host.isAway ? {} : { act: { name: SHOW_FILE, run: () => it.host.reveal(it.themes.folder) } }),
      }] : []),
    ],
  }];
}
