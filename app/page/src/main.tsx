import { createRoot } from "react-dom/client";
import "./design/window.css";
import "./design/app.css";
import "./design/list.css";
import "./design/sheets.css";
import { Desk } from "./model/desk";
import type { Host } from "./model/host";
import { Place } from "./model/place";
import { App } from "./ui/App";

/** The Tauri shell, or in development a host that plays the scenes of the design. */
async function hostOf(): Promise<Host & { shellAnswered?: boolean }> {
  if ("isTauri" in window) return new (await import("./host/tauri")).TauriHost();
  if (import.meta.env.DEV || import.meta.env.MODE === "scenes") return new (await import("./host/scenes")).SceneHost();
  throw new Error("There is no host for this page");
}

const host = await hostOf();
const desk = new Desk(host);
const place = new Place(desk);
createRoot(document.getElementById("root")!).render(
  <App desk={desk} place={place} shellAnswered={() => host.shellAnswered ?? true} />,
);
void desk.start();
