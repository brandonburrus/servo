import type * as Servo from "servo-protocol";
import { Store } from "./store";

type Ask = (text: string, withIgnored: boolean) => Promise<Servo.FoundFiles>;

/** The search for a file by its name. */
export class Named extends Store {
  text = "";
  /** The files that it found, the best first. What was found before stays until the next are there. */
  found: { path: string; isDim: boolean }[] = [];
  /** What they were found for. Nothing before the first answer. */
  foundFor: string | null = null;
  /** The one that Return opens. */
  at = 0;
  private withIgnored = false;
  private asked = 0;

  constructor(private readonly ask: Ask) {
    super();
  }

  /** Whether the list stands in the place of the tree. */
  get isOn() {
    return this.text.trim() !== "" && this.foundFor !== null;
  }
  get path(): string | null {
    return this.found[this.at]?.path ?? null;
  }

  look(text: string, withIgnored: boolean) {
    const isSame = text.trim() === this.text.trim() && withIgnored === this.withIgnored;
    this.text = text;
    this.withIgnored = withIgnored;
    if (!isSame) void this.read();
    this.changed();
  }
  /** Ask again, as when files came or went. */
  again() {
    if (this.text.trim()) void this.read(this.path);
  }
  move(by: 1 | -1) {
    this.at = Math.max(0, Math.min(this.found.length - 1, this.at + by));
    this.changed();
  }
  choose(path: string) {
    this.at = Math.max(0, this.found.findIndex((it) => it.path === path));
    this.changed();
  }

  private async read(kept: string | null = null) {
    const mine = (this.asked += 1);
    const text = this.text.trim();
    if (!text) {
      this.found = [];
      this.foundFor = null;
      return;
    }
    const all = await this.ask(text, this.withIgnored).catch((): Servo.FoundFiles => ({ paths: [] }));
    if (mine !== this.asked) return;
    const ignored = new Set(all.ignored);
    this.found = all.paths.map((path) => ({ path, isDim: ignored.has(path) }));
    this.foundFor = text;
    this.at = Math.max(0, this.found.findIndex((it) => it.path === kept));
    this.changed();
  }
}
