import { type ReactNode, useLayoutEffect } from "react";
import { createRoot } from "react-dom/client";
import "./design/window.css";
import "./design/app.css";
import "./design/list.css";
import "./design/sheets.css";
import "./design/manage.css";
import "./design/reading.css";
import "./design/web.css";
import "./design/browser.css";
import type { WebHost } from "./host/web";
import { Desk } from "./model/desk";
import type { Host } from "./model/host";
import { Looks } from "./model/look";
import { Place } from "./model/place";
import type { Server } from "./model/server";
import { Settings } from "./model/settings";
import { App } from "./ui/App";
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
/** What a browser needs beside the page, once there is somebody to ask. */
const beside = (server: Server) => web?.beside(host as WebHost, looks, server);

/** A window appears with what is in it, and not before. */
function Drawn({ children }: { children: ReactNode }) {
  useLayoutEffect(() => host.drawn(), []);
  return children;
}
// The window of the settings is the same page, asked for them.
const page = new URLSearchParams(location.search).get("settings");
if (page !== null) {
  const settings = new Settings(host);
  beside(settings.server);
  root.render(<Drawn><SettingsWindow settings={settings} looks={looks} first={page} /></Drawn>);
  void settings.start();
} else {
  const desk = new Desk(host);
  const place = new Place(desk);
  beside(desk.server);
  web?.follows(place);
  web?.shares(host as WebHost, desk);
  root.render(<Drawn><App desk={desk} place={place} looks={looks} shellAnswered={() => host.shellAnswered ?? true} /></Drawn>);
  void desk.start();
}
