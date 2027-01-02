import { createRoot } from "react-dom/client";
import "./design/window.css";
import "./design/app.css";
import "./design/list.css";
import "./design/sheets.css";
import "./design/manage.css";
import "./design/reading.css";
import "./design/web.css";
import "./design/quick.css";
import "./design/pulls.css";
import "./design/began.css";
import "./design/inspector.css";
import "./design/browser.css";
import "./design/widgets.css";
import "./design/canvas.css";
import "./design/mcp-view.css";
import "./design/empty.css";
import "./design/automate.css";
import "./design/attention.css";
import "./design/plan.css";
import "./design/dictate.css";
import "./design/look.css";
import type { WebHost } from "./host/web";
import type { Host } from "./model/host";
import { Looks } from "./model/look";

/** The Tauri shell, a browser, or in development a host that plays the scenes of the design. */
async function hostOf(): Promise<Host & { shellAnswered?: boolean }> {
  if (window.servoButtons) return new (await import("./host/linux")).LinuxHost();
  if ("isTauri" in window) return new (await import("./host/mac")).MacHost();
  if (import.meta.env.DEV || import.meta.env.MODE === "scenes") return new (await import("./host/scenes")).SceneHost();
  return new (await import("./host/web")).WebHost();
}

/**
 * The windows of the settings and of the panel are the same page, asked for them. Each loads only what it draws, since the
 * whole app takes a while to read, and it starts to before it is known how the app looks.
 */
const asked = new URLSearchParams((globalThis as { SCENE?: string }).SCENE ?? location.search);
const page = asked.get("settings");
document.documentElement.classList.toggle("filled", !asked.has("quick"));
const settingsParts = () => Promise.all([import("./model/settings"), import("./ui/Settings")]);
const early: Promise<unknown> = page !== null ? settingsParts() : asked.has("quick") ? import("./ui/Quick") : import("./app");
// What it is needed for says so when it can't be loaded.
early.catch(() => {});

const host = await hostOf();
host.fills((isFull) => document.documentElement.classList.toggle("full", isFull));
if (host.window) {
  const { left, right } = host.window;
  document.documentElement.classList.add("own");
  document.documentElement.classList.toggle("bare", !left.length);
  document.documentElement.style.cssText += `--lefts:${left.length};--rights:${right.length}`;
}
const looks = new Looks(host);
await looks.start();
const root = createRoot(document.getElementById("root")!);
const web = host.isAway ? await import("./web") : null;
await web?.enters(host as WebHost, looks, root);
// A browser has the settings over the page.
if (page !== null && !web) {
  const [{ Settings }, { KeptSettings, SettingsWindow }] = await settingsParts();
  const settings = new Settings(host);
  if (host.opens) root.render(<KeptSettings settings={settings} looks={looks} first={page} />);
  else {
    void settings.start();
    root.render(<SettingsWindow settings={settings} looks={looks} first={page} />);
  }
} else if (asked.has("quick") && host.panel) {
  const { QuickPanel } = await import("./ui/Quick");
  root.render(<QuickPanel panel={host.panel} host={host} looks={looks} />);
} else (await import("./app")).draws(host, looks, root, web);
