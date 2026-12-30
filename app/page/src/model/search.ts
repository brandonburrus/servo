import type * as Servo from "servo-protocol";
import type { Desk } from "./desk";
import { Problem } from "./server";
import { Store } from "./store";

/** From this many letters on, what was said is searched too. */
export const LEAST = 3;
const WAIT = 160;

/** Looks for words in what was said. Servo runs one search at a time, so only the last one asked for is answered. */
export class Search extends Store {
  /** What the results are for. */
  text = "";
  found: Servo.FoundRow[] = [];
  isBusy = false;
  private wanted = "";
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly desk: Desk) {
    super();
  }

  for(text: string, root: string | null = null) {
    const wanted = text.trim();
    clearTimeout(this.timer);
    this.wanted = wanted;
    if (wanted.length < LEAST) {
      this.stands("", [], false);
      return;
    }
    // What was found before stays until there is something new, so that nothing jumps.
    this.isBusy = true;
    this.changed();
    this.timer = setTimeout(() => {
      this.desk.server.call("sessions.search", { text: wanted, project: root }, (it) => {
        if (this.wanted !== wanted) return;
        this.stands(wanted, it instanceof Problem ? [] : it.sessions, false);
      });
    }, WAIT);
  }
  private stands(text: string, found: Servo.FoundRow[], isBusy: boolean) {
    this.text = text;
    this.found = found;
    this.isBusy = isBusy;
    this.changed();
  }

  has = (id: string) => this.found.some((it) => it.session.id === id);
}
