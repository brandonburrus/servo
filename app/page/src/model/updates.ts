import type { OwnUpdates } from "./host";
import { Store } from "./store";

/** The app asks that often. Whether that reaches the network is the shell's to say, which looks once a day. */
const ASKS = 60 * 60_000;

type State =
  | { is: "found"; version: string }
  | { is: "installing"; version: string }
  | { is: "installed"; version: string }
  | { is: "failed"; version: string; why: string };

/** A newer version of the app, from the look to the start of it. */
export class Updates extends Store {
  state: State | null = null;
  private away: string | null = null;
  private timer?: ReturnType<typeof setInterval>;

  constructor(private readonly own: OwnUpdates | undefined) {
    super();
  }

  begin() {
    if (!this.own || this.timer !== undefined) return;
    void this.look();
    this.timer = setInterval(() => void this.look(), ASKS);
  }

  private async look() {
    const version = await this.own!.found().catch(() => null);
    // What the owner has begun says more than another look.
    if (version && version !== this.away && (!this.state || this.state.is === "found")) this.is({ is: "found", version });
  }

  async install() {
    if (!this.state || this.state.is === "installing") return;
    const { version } = this.state;
    this.is({ is: "installing", version });
    try {
      this.is({ is: await this.own!.install() ? "installed" : "found", version });
    } catch (error) {
      this.is({ is: "failed", version, why: String(error) });
    }
  }

  /** Say no more of this version until the app starts again. */
  drop() {
    this.away = this.state?.version ?? null;
    this.is(null);
  }

  private is(state: State | null) {
    this.state = state;
    this.changed();
  }
}
