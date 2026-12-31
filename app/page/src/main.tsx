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
import "./design/automate.css";
import "./design/plan.css";
import type { WebHost } from "./host/web";
import { Keeper } from "./model/browser/keeper";
import { Desk } from "./model/desk";
import type { Host } from "./model/host";
import { Looks } from "./model/look";
import { Place } from "./model/place";
import { Quick } from "./model/quick";
import { Settings } from "./model/settings";
import { App } from "./ui/App";
import { QuickPanel } from "./ui/Quick";
import { SettingsWindow } from "./ui/Settings";

/** The Tauri shell, a browser, or in development a host that plays the scenes of the design. */
async function hostOf(): Promise<Host & { shellAnswered?: boolean }> {
  if ("isTauri" in window) return new (await import("./host/tauri")).TauriHost();
  if (import.meta.env.DEV || import.meta.env.MODE === "scenes") return new (await import("./host/scenes")).SceneHost();
  return new (await import("./host/web")).WebHost();
}

const host = await hostOf();
host.fills((isFull) => document.documentElement.classList.toggle("full", isFull));
const looks = new Looks(host);
await looks.start();
const root = createRoot(document.getElementById("root")!);
const web = host.isAway ? await import("./web") : null;
await web?.enters(host as WebHost, looks, root);
// The windows of the settings and of the panel are the same page, asked for them. A browser has the settings over the page.
const asked = new URLSearchParams(location.search);
const page = asked.get("settings");
if (page !== null && !web) {
  const settings = new Settings(host);
  root.render(<SettingsWindow settings={settings} looks={looks} first={page} />);
  void settings.start();
} else if (asked.has("quick") && host.panel) {
  root.render(<QuickPanel panel={host.panel} host={host} looks={looks} />);
} else {
  const desk = new Desk(host);
  const place = new Place(desk);
  web?.beside(host as WebHost, looks, desk.server);
  web?.follows(place);
  web?.shares(host as WebHost, desk);
  web?.settles(host as WebHost, looks);
  root.render(<App desk={desk} place={place} looks={looks} shellAnswered={() => host.shellAnswered ?? true} />);
  if (host.panel) new Quick(desk, place, host.panel).start();
  if (host.panel) new Keeper(desk, host.panel).start();
  void desk.start();
}
