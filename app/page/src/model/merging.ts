import type * as Servo from "servo-protocol";
import type { Conversation } from "./conversation";
import type { PullMark } from "./pulls";
import type { Server } from "./server";
import { Store } from "./store";
import type { Asks } from "./undo";

export type MergeOptions = Servo.AutoMergeSettings;
/** What Servo looks after when the owner has not said anything yet. */
const USUAL: MergeOptions = { ci: true, comments: true, conflicts: true, reply: true, resolve: true, merge: "ask" };
const KEYS = ["ci", "comments", "conflicts", "reply", "resolve", "merge"] as const;
const isSame = (a: MergeOptions, b: MergeOptions) => KEYS.every((key) => a[key] === b[key]);

/** What a conversation lends for it. */
interface Around {
  asks: Asks;
  server(): Server;
  fails(error: unknown): void;
  /** Show a pull request that was just made. */
  shows(number: number): void;
  settingsChanged(): void;
}

/** How the pull request of one session comes about, and what auto-merge does with it. */
export class Merging extends Store {
  /** For the pull request that is to be made. */
  isDraft = false;
  isOnAtOnce = false;
  /** What was chosen for a pull request and Servo does not have yet, by its number. The one to be made is 0. */
  private chosen = new Map<number, MergeOptions>();
  /** What the owner has to agree to before auto-merge goes on. */
  asks: { number: number; all: string[] } | null = null;
  /** The pull requests that Servo is turning auto-merge on or off for. */
  private readonly turning = new Set<number>();
  /** Set while the request to create one is on its way. */
  private isAsking = false;
  /** Set from the request on until its turn is over. */
  private waits = false;
  private hasBegun = false;
  private before = new Set<number>();
  /** The one that was made here, until the project's pull requests say so too. */
  made: PullMark | null = null;
  /** Whether there is something that a pull request could be made of. Nothing until that was looked up. */
  get hasWork(): boolean | null {
    return this.work?.pull === this.pullNow ? this.work.has : null;
  }
  /** What was found, and which pull request the branch had then: once that is merged, the answer is another. */
  private work: { has: boolean; pull: string } | null = null;
  private get pullNow() {
    const it = this.at.pullHere;
    return it ? `${it.number} ${it.state}` : "";
  }
  /** Another branch was checked out. */
  forgetsWork() {
    this.work = null;
  }
  private seeking: Promise<void> | null = null;
  private seeksAgain = false;
  private saves: Promise<unknown> = Promise.resolve();

  constructor(private readonly at: Conversation, private readonly around: Around) {
    super();
  }

  /** Whether Servo is at work on a pull request. */
  get isMaking(): boolean {
    return this.isAsking || (!!this.at.merge?.opening && (this.waits || this.at.isWorking));
  }

  get usual(): MergeOptions {
    return this.at.merge?.defaults ?? USUAL;
  }
  optionsOf(number: number): MergeOptions {
    return this.chosen.get(number) ?? this.at.mergeOf(number)?.on?.settings ?? this.usual;
  }
  isUsual = (number: number) => isSame(this.optionsOf(number), this.usual);
  isOn = (number: number) => (number ? !!this.at.mergeOf(number)?.on : this.isOnAtOnce);
  isTurning = (number: number) => this.turning.has(number);

  put(change: (it: Merging) => void) {
    change(this);
    this.changed();
  }

  /** The session did something, or auto-merge did. */
  looks() {
    if (this.waits) {
      if (this.at.isWorking) this.hasBegun = true;
      else if (this.hasBegun) this.waits = false;
      this.finds();
    }
    this.changed();
  }
  /** Whether the pull request that was asked for is there. */
  private finds() {
    const it = this.at.merge?.pulls.find((one) => !this.before.has(one.number));
    if (!it || this.at.merge?.opening) return;
    this.waits = false;
    this.made = { number: it.number, state: it.state, title: it.title, url: it.url ?? "" };
    this.chosen.delete(0);
    this.at.repository.readBranches(true, true);
    this.at.repository.readOpen(true);
    this.around.shows(it.number);
  }

  /**
   * Look whether the branch has anything that its base lacks, committed or not. What a merged pull request brought is
   * there already, so after one only what is not committed counts.
   */
  seeksWork(): Promise<void> {
    this.seeksAgain = !!this.seeking;
    this.seeking ??= (async () => {
      do {
        this.seeksAgain = false;
        const [was, pull] = [this.hasWork, this.pullNow];
        const has = await this.findsWork();
        // Opening the session can say which branch it is on.
        if (pull !== this.pullNow) this.seeksAgain = true;
        if (has === null || this.seeksAgain) continue;
        this.work = { has, pull };
        if (has !== was) this.changed();
      } while (this.seeksAgain);
      this.seeking = null;
    })();
    return this.seeking;
  }
  private async findsWork(): Promise<boolean | null> {
    const { asks } = this.around;
    try {
      const { views } = await asks.ask("changes.views", {});
      const kinds = this.at.pullHere?.state === "merged" ? ["uncommitted"] : ["branch", "uncommitted"];
      const view = kinds.map((kind) => views.find((it) => it.kind === kind)).find((it) => it);
      return !!view && (await asks.ask("changes", { view })).files.length > 0;
    } catch {
      // It stays as it was known, and is looked up again with the next change.
      return null;
    }
  }

  /** Have Servo commit, push, and create the pull request. */
  async make() {
    if (this.isMaking) return;
    this.isAsking = true;
    this.changed();
    try {
      if (!this.at.merge) await this.at.readMerge();
      this.before = new Set(this.at.merge?.pulls.map((it) => it.number));
      this.hasBegun = false;
      this.waits = true;
      await this.around.asks.ask("auto_merge.open", { draft: this.isDraft, ...(this.isOnAtOnce ? { settings: this.optionsOf(0) } : {}) });
      await this.at.readMerge();
    } catch (error) {
      this.waits = false;
      this.around.fails(error);
    }
    this.isAsking = false;
    this.looks();
  }

  /** Turn auto-merge on or off. `agreed` is what the owner said yes to. */
  async turn(number: number, isOn: boolean, agreed: string[] = []) {
    if (!number) return this.put((it) => (it.isOnAtOnce = isOn));
    if (this.turning.has(number)) return;
    this.turning.add(number);
    this.asks = null;
    this.changed();
    try {
      // A session that is only looked at has not said how it stands, and it can be on already.
      if (isOn && !this.at.merge) await this.at.readMerge();
      if (isOn && !this.isOn(number)) {
        // Servo knows what is usual when the app doesn't.
        const settings = this.at.merge || this.chosen.has(number) ? { settings: this.optionsOf(number) } : {};
        const { asks = [] } = await this.around.asks.ask("auto_merge.start", { number, ...settings, agreed });
        if (asks.length) this.asks = { number, all: asks };
      } else if (!isOn) await this.around.asks.ask("auto_merge.stop", { number });
      await this.at.readMerge();
    } catch (error) {
      this.around.fails(error);
    }
    this.turning.delete(number);
    this.changed();
  }

  /** Choose what auto-merge does. It is shown at once, and taken back when Servo refuses it. */
  set(number: number, to: MergeOptions) {
    this.chosen.set(number, to);
    this.changed();
    if (!number || !this.isOn(number)) return;
    this.saves = this.saves.then(async () => {
      if (this.chosen.get(number) !== to) return;
      try {
        await this.around.asks.ask("auto_merge.set", { number, settings: to });
        await this.at.readMerge();
      } catch (error) {
        this.around.fails(error);
      }
      if (this.chosen.get(number) === to) this.chosen.delete(number);
      this.changed();
    });
  }

  /** Have every pull request start with these. */
  async keep(number: number) {
    const to = this.optionsOf(number);
    try {
      for (const key of KEYS) if (to[key] !== this.usual[key] || !this.at.merge?.defaults) await this.around.server().ask("config.set", { key: `auto_merge.${key}`, value: to[key] });
      this.around.settingsChanged();
      if (this.at.merge) this.at.merge.defaults = to;
    } catch (error) {
      this.around.fails(error);
    }
    this.changed();
  }
}
