import { type ReactNode, useLayoutEffect } from "react";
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
import "./design/inspector.css";
import { Desk } from "./model/desk";
import type { Host } from "./model/host";
import { Looks } from "./model/look";
import { Place } from "./model/place";
import { Quick } from "./model/quick";
import { Settings } from "./model/settings";
import { App } from "./ui/App";
import { QuickPanel } from "./ui/Quick";
import { SettingsWindow } from "./ui/Settings";

/** The Tauri shell, or in development a host that plays the scenes of the design. */
async function hostOf(): Promise<Host & { shellAnswered?: boolean }> {
  if ("isTauri" in window) return new (await import("./host/tauri")).TauriHost();
  if (import.meta.env.DEV || import.meta.env.MODE === "scenes") return new (await import("./host/scenes")).SceneHost();
  throw new Error("There is no host for this page");
}

const host = await hostOf();
host.fills((isFull) => document.documentElement.classList.toggle("full", isFull));
const looks = new Looks(host);
await looks.start();
const root = createRoot(document.getElementById("root")!);
/** A window appears with what is in it, and not before. */
function Drawn({ children }: { children: ReactNode }) {
  useLayoutEffect(() => host.drawn(), []);
  return children;
}
// The windows of the settings and of the panel are the same page, asked for them.
const asked = new URLSearchParams(location.search);
const page = asked.get("settings");
if (page !== null) {
  const settings = new Settings(host);
  root.render(<Drawn><SettingsWindow settings={settings} looks={looks} first={page} /></Drawn>);
  void settings.start();
} else if (asked.has("quick") && host.panel) {
  root.render(<QuickPanel panel={host.panel} host={host} looks={looks} />);
} else {
  const desk = new Desk(host);
  const place = new Place(desk);
  root.render(<Drawn><App desk={desk} place={place} looks={looks} shellAnswered={() => host.shellAnswered ?? true} /></Drawn>);
  if (host.panel) new Quick(desk, place, host.panel).start();
  void desk.start();
}
