import type * as Servo from "servo-protocol";
import { bytesOf } from "./pictures";
import { Store } from "./store";

/** So many are asked for at once, so that a long list of people doesn't hold up what else is asked. */
const AT_ONCE = 6;
/** Somebody without a picture is asked about again after this long, when they are drawn anew. */
const AGAIN = 60_000;

/** The pictures of people on GitHub, by login. The page loads nothing itself, so Servo reads them. */
export class Faces extends Store {
  private known = new Map<string, { url: string | null; at: number }>();
  private asked = new Set<string>();
  private waits: string[] = [];
  private running = 0;
  /** Counts what was forgotten, so that an answer for another login is not taken. */
  private since = 0;

  constructor(private readonly ask: (login: string) => Promise<Servo.Face>) {
    super();
  }

  /** Where the picture of `who` is, `null` when there is none, and `undefined` while that isn't known. */
  of(who: string): string | null | undefined {
    return this.known.get(who)?.url;
  }

  /** Ask for the one of `who`, unless that was done. */
  want(who: string) {
    const it = this.known.get(who);
    if (this.asked.has(who) || (it && (it.url || Date.now() - it.at < AGAIN))) return;
    this.asked.add(who);
    this.waits.push(who);
    this.next();
  }

  /** The bytes of `who` were no picture after all. */
  isBroken(who: string) {
    this.keep(who, null);
  }

  forget() {
    this.since += 1;
    for (const { url } of this.known.values()) if (url) URL.revokeObjectURL(url);
    this.known.clear();
    this.asked.clear();
    this.waits = [];
    this.changed();
  }

  private next() {
    while (this.running < AT_ONCE && this.waits.length) void this.read(this.waits.shift()!);
  }
  private async read(who: string) {
    this.running += 1;
    const mine = this.since;
    const it = await this.ask(who).catch(() => null);
    this.running -= 1;
    if (mine === this.since) {
      this.asked.delete(who);
      this.keep(who, it?.data_b64 ? URL.createObjectURL(new Blob([bytesOf(it.data_b64)], { type: it.media_type ?? "" })) : null);
    }
    this.next();
  }
  private keep(who: string, url: string | null) {
    const was = this.known.get(who);
    if (was?.url) URL.revokeObjectURL(was.url);
    this.known.set(who, { url, at: Date.now() });
    if (!was || was.url !== url) this.changed();
  }
}
