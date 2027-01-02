import type { Root } from "react-dom/client";
import type { WebHost } from "./host/web";
import { Keeper } from "./model/browser/keeper";
import { Desk } from "./model/desk";
import type { Host } from "./model/host";
import type { Looks } from "./model/look";
import { Place } from "./model/place";
import { Quick } from "./model/quick";
import { App } from "./ui/App";

/** Draw the main window. `web` is what only a browser has. */
export function draws(host: Host & { shellAnswered?: boolean }, looks: Looks, root: Root, web: typeof import("./web") | null) {
  const desk = new Desk(host);
  const place = new Place(desk);
  web?.beside(host as WebHost, looks, desk.server);
  web?.follows(place);
  web?.shares(host as WebHost, desk);
  web?.settles(host as WebHost, looks);
  root.render(<App desk={desk} place={place} looks={looks} shellAnswered={() => host.shellAnswered ?? true} />);
  if (host.panel) new Quick(desk, place, host.panel, looks).start();
  if (host.panel) new Keeper(desk, host.panel).start();
  void desk.start();
}
