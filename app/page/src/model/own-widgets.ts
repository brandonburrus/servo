import type * as Servo from "servo-protocol";
import { Problem, type Server } from "./server";

/** What the owner is asked about one of their widgets. */
export type Asking =
  /** Whether it may be on. `offer` is null until Servo has tried it, which can take seconds. */
  | { is: "look"; name: string; offer: Servo.WidgetOffer | null; problem: Problem | null; isBusy: boolean }
  | { is: "remove"; name: string; problem: Problem | null; isBusy: boolean };

/** The owner's widgets, for the settings. */
export class OwnWidgets {
  all: Servo.OwnWidgets | null = null;
  problem: Problem | null = null;
  asking: Asking | null = null;
  private refusals = new Map<string, Problem>();
  private reading = 0;

  /** `isOther` hears when sessions show something else now. */
  constructor(private readonly server: Server, private readonly isOther: () => void, private readonly changed: () => void) {}

  refusal = (name: string) => this.refusals.get(name);

  async read() {
    const mine = (this.reading += 1);
    try {
      const all = await this.server.ask("widgets.list", {});
      if (mine !== this.reading) return;
      this.all = all;
      this.problem = null;
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.reading || problem.code === "gone") return;
      this.problem = problem;
    }
    this.changed();
  }

  /** Show a change at once, and take it back when Servo refuses it. */
  set(change: Servo.SetWidget) {
    const { name, on, place } = change;
    this.refusals.delete(name);
    this.reading += 1;
    if (this.all)
      this.all = {
        ...this.all,
        widgets: this.all.widgets.map((it) => (it.name !== name ? it : { ...it, ...(on == null ? {} : { state: on ? "on" : "off" }), ...(place == null ? {} : { place }) })),
      };
    this.changed();
    void this.does(this.server.ask("widgets.set", change)).then((problem) => problem && this.refusals.set(name, problem)).then(() => this.read());
  }

  private async does(it: Promise<unknown>): Promise<Problem | null> {
    try {
      await it;
      this.isOther();
      return null;
    } catch (error) {
      return Problem.of(error);
    }
  }

  // Asking

  private asks(it: Asking | null) {
    this.asking = it;
    this.changed();
  }
  close() {
    this.asks(null);
  }
  /** Try the widget, and show what it does before it is on. */
  looksAt(name: string) {
    const mine: Asking = { is: "look", name, offer: null, problem: null, isBusy: false };
    this.refusals.delete(name);
    this.asks(mine);
    this.server.ask("widgets.look", { name }).then(
      (offer) => this.asking === mine && this.asks({ ...mine, offer }),
      (error: unknown) => this.asking === mine && this.asks({ ...mine, problem: Problem.of(error) }),
    );
  }
  asksToRemove(name: string) {
    this.asks({ is: "remove", name, problem: null, isBusy: false });
  }

  /** Turn on what the owner has seen. */
  async turnOn(withoutMessages: boolean) {
    const { asking } = this;
    if (asking?.is !== "look" || !asking.offer || asking.isBusy) return;
    const { digest } = asking.offer;
    await this.finish(asking, this.server.ask("widgets.turn_on", { name: asking.name, digest, ...(withoutMessages ? { without_messages: true } : {}) }));
  }
  async remove() {
    const { asking } = this;
    if (asking?.is === "remove" && !asking.isBusy) await this.finish(asking, this.server.ask("widgets.remove", { name: asking.name }));
  }
  private async finish(asking: Asking, it: Promise<unknown>) {
    const busy = { ...asking, problem: null, isBusy: true };
    this.asks(busy);
    const problem = await this.does(it);
    await this.read();
    if (this.asking === busy) this.asks(problem && { ...busy, problem, isBusy: false });
  }
}
