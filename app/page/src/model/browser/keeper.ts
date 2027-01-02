import type { PanelHost } from "../quick";
import { Problem, type Server } from "../server";
import type { Browser } from "./browser";
import { Cdp, type Told } from "./cdp";
import type { Forgets, Forgot } from "./profiles";
import type { Views, Watcher } from "./views";

/** What the main window has that the settings need. */
interface Main {
  readonly server: Server;
  readonly views: Views | null;
  /** Of each session that is in memory. */
  readonly browsers: Browser[];
}

/** Nobody sees the page that it cleans up in. */
const NOBODY: Watcher = { touched() {}, wants() {}, crashed() {}, closed() {}, gives() {}, writes() {} };

/** Delete all that pages saved for a project. Pages that open from now on get the new profile. */
export async function clears({ server, browsers }: Pick<Main, "server" | "browsers">, { project, profile }: { project: string; profile: string }) {
  await server.ask("browser.clear", { project });
  for (const it of browsers) it.restarts(profile);
}

/** Does what the settings want of the browser, which only the main window can reach. */
export class Keeper {
  constructor(private readonly main: Main, private readonly panel: PanelHost) {}

  start() {
    this.panel.told((it) => {
      const asked = it as Forgets;
      if (asked.is !== "browser") return;
      const says = (problem?: Problem) => {
        const { message, hint } = problem ?? {};
        this.panel.tell({ is: "browser-did", n: asked.n, ...(message ? { problem: { message, hint } } : {}) } satisfies Forgot);
      };
      this.does(asked).then(() => says(), (error: unknown) => says(Problem.of(error)));
    });
  }

  private async does(asked: Forgets) {
    const { server, browsers } = this.main;
    const { project, profile } = asked;
    switch (asked.does) {
      case "forget":
        await server.ask("browser.forget", { project, site: asked.site });
        for (const it of browsers) it.forgets(asked.site, project, profile);
        return;
      case "clear":
        return clears(this.main, asked);
      case "clear-site":
        await this.clearsSite(project, asked.site);
        for (const it of browsers) it.reloads(profile, asked.site);
    }
  }

  /** Any page of a profile can delete what is in all of it, so this has one of its own, with nothing in it. */
  private async clearsSite(project: string, site: string) {
    const { views } = this.main;
    if (!views) return;
    try {
      const admitted = await views.admit(this, { project, allow: [], deny: [] });
      let gone = () => {};
      const { view, wire } = await views.open(admitted, { ...NOBODY, closed: () => gone() });
      const cdp = new Cdp(wire);
      gone = () => cdp.end();
      try {
        const { cookies } = await cdp.send("Network.getAllCookies");
        const its = (cookies as Told[]).filter((it) => it.domain.replace(/^\./, "") === site);
        await Promise.all(its.map(({ name, domain, path, partitionKey }) =>
          cdp.send("Network.deleteCookies", { name, domain, path, ...(partitionKey ? { partitionKey } : {}) })));
        for (const origin of [`https://${site}`, `http://${site}`]) await cdp.send("Storage.clearDataForOrigin", { origin, storageTypes: "all" });
      } finally {
        cdp.end();
        views.close(view);
      }
    } finally {
      views.letGo(this);
    }
  }
}
