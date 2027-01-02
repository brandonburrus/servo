import type * as Servo from "servo-protocol";
import { type CallKind, callIn } from "./calls";
import type { Conversation } from "./conversation";
import type { Desk } from "./desk";
import type { OwnUpdates } from "./host";
import type { Place } from "./place";
import { isPending } from "./pulls";
import { spelled } from "./seen";
import { Problem, type Server } from "./server";
import { CHATS } from "./sidebar";
import { Store } from "./store";
import { Updates } from "./updates";

/** One thing that waits for the owner and is not in the conversation they read. */
export interface Waiting {
  /** The same as long as it is about the same. It begins with the kind. */
  key: string;
  icon: "circle-x" | "triangle-alert" | "arrow-right-left" | "git-pull-request-arrow" | "message-circle-question-mark" | "calendar-clock" | "brain" | "lightbulb" | "download";
  /** What a session calls the owner for, whose icon and color it has. */
  call?: CallKind;
  text: string;
  /** What its button says, and does. Without one there is nothing to do but to wait. */
  act?: string;
  does: () => void;
  /** It can't go on without the owner. */
  isUrgent: boolean;
  /** It only tells something, so it goes by itself. */
  isNews: boolean;
  /** Put it away, until there is more of it. */
  drop: () => void;
}

/** After this many reviews in a row without an answer, the reviewer is silent. The terminal has the same. */
const SILENT_AFTER = 3;
export const isSilent = (it: Servo.ReviewerReport | null | undefined): boolean => {
  const last = it?.reviews?.slice(-SILENT_AFTER) ?? [];
  return last.length === SILENT_AFTER && last.every((one) => one.result === "failed");
};

const many = (n: number, one: string) => `${n} ${one}${n === 1 ? "" : "s"}`;
export const newsOf = ({ ran, unfinished }: Servo.AutomationNews) =>
  `${many(ran, "automation run")} since last time${unfinished ? `, ${unfinished} did not finish` : ""}`;

/** Where this page keeps how many suggestions of each project the owner has put away. */
const KEPT = "suggestions";
type Counts = Record<string, number>;
const kept = (): Counts => {
  try {
    return JSON.parse(localStorage.getItem(KEPT) ?? "{}") as Counts;
  } catch {
    return {};
  }
};

/** What waits for the owner, for the line over the message field. */
export class Attention extends Store {
  private counts = new Map<string, Servo.Attention>();
  private news: Servo.AutomationNews | null = null;
  private hasAsked = false;
  private reading = new Set<string>();
  private again = new Set<string>();
  /** What was put away: the keys, and how many there were of what is counted. */
  private away = new Set<string>();
  private memories: Counts = {};

  private readonly updates: Updates;

  constructor(private readonly server: () => Server, updates?: OwnUpdates) {
    super();
    this.updates = new Updates(updates);
    this.updates.subscribe(() => this.changed());
  }

  /** Ask what the automations did, once, since Servo tells it once. */
  begin() {
    this.updates.begin();
    if (this.hasAsked) return;
    this.hasAsked = true;
    this.server().call("automations.news", {}, (it) => {
      if (it instanceof Problem || !it.ran) return;
      this.news = it;
      this.changed();
    });
  }

  /** Look again at what waits for the project at `root`. */
  read(root: string) {
    if (this.server().state.is !== "ready") return;
    if (this.reading.has(root)) return void this.again.add(root);
    this.reading.add(root);
    this.server().call("attention.read", root === CHATS ? {} : { cwd: root }, (it) => {
      this.reading.delete(root);
      // What is not known is not worth a word here.
      if (!(it instanceof Problem)) this.takes(root, it);
      if (this.again.delete(root)) this.read(root);
    });
  }

  private takes(root: string, it: Servo.Attention) {
    const known = this.counts.get(root);
    // Once some are dealt with, a new one counts again.
    if (it.memories < (this.memories[root] ?? 0)) this.memories[root] = it.memories;
    const marks = kept();
    if (it.suggestions < (marks[root] ?? 0)) this.keeps(root, it.suggestions);
    if (known?.memories === it.memories && known.suggestions === it.suggestions) return;
    this.counts.set(root, it);
    this.changed();
  }
  private keeps(root: string, suggestions: number) {
    localStorage.setItem(KEPT, JSON.stringify({ ...kept(), [root]: suggestions }));
  }

  /** All that waits, as the terminal has it: what needs the owner first. `nameOf` is the name of a model. */
  of(at: Conversation, place: Place, hasSide: boolean, nameOf: (model: string) => string): Waiting[] {
    const { desk } = place;
    const all = [...(hasSide ? [] : this.sessions(desk, at, place)), ...this.ofSession(at, place, nameOf), ...this.counted(at, place), ...this.update(place)];
    // What is over and comes back is new.
    for (const key of this.away) {
      const [kind, of] = key.split(" ");
      const isOver = kind === "session" ? !desk.lists.waiting.some((it) => sessionKey(it) === key) : of === nameIn(at) && !all.some((it) => it.key === key);
      if (isOver) this.away.delete(key);
    }
    return all.filter((it) => !this.away.has(it.key));
  }

  /** Whoever looks at one has dealt with it, as far as this line goes. */
  private item(key: string, is: Omit<Waiting, "key" | "isUrgent" | "isNews" | "drop"> & Partial<Waiting>): Waiting {
    const drop = is.drop ?? (() => {
      this.away.add(key);
      this.changed();
    });
    return { isUrgent: false, isNews: false, ...is, key, drop, does: () => { drop(); is.does(); } };
  }

  private sessions(desk: Desk, at: Conversation, place: Place): Waiting[] {
    return desk.lists.waiting.filter((it) => it.id !== at.session).map((it) => {
      const call = callIn(desk, it);
      // It stays until it is answered, and while it is in view the line leaves it out.
      const line = this.item(sessionKey(it), {
        ...(it.mark === "failed" ? { icon: "circle-x", text: `“${spelled(it.name)}” failed`, act: "Show" }
        : it.mark === "paused" ? { icon: "triangle-alert", text: `“${spelled(it.name)}” is paused`, act: "Show" }
        : { icon: "triangle-alert", text: `“${spelled(it.name)}” needs you`, act: "Answer" }),
        ...(call ? { call: call.kind } : {}), isUrgent: true, does: () => {},
      });
      return { ...line, does: () => place.open(it.id) };
    });
  }

  private ofSession(at: Conversation, place: Place, nameOf: (model: string) => string): Waiting[] {
    const here = nameIn(at);
    const all: Waiting[] = [];
    if (at.mode === "auto" && at.hasSilentReviewer)
      all.push(this.item(`reviewer ${here}`, {
        icon: "triangle-alert", text: "The permission reviewer is not answering", act: "Choose another", isUrgent: true,
        does: () => place.desk.host.openSettings("permissions"),
      }));
    const main = at.model?.main;
    if (main)
      all.push(this.item(`backup ${here} ${main}`, {
        icon: "arrow-right-left", text: `${nameOf(main)} is not answering, using ${nameOf(at.model!.name)} as your backup for now`,
        act: `Try ${nameOf(main)}`, isUrgent: true, does: () => void at.set({ model: main }),
      }));
    const pull = at.pull;
    const failed = pull && isPending(pull.state) ? at.repository.failedOf(pull.number) : 0;
    if (failed)
      all.push(this.item(`pull ${here} ${pull!.number} ${failed}`, {
        icon: "git-pull-request-arrow", text: `${many(failed, "check")} failed on #${pull!.number}`, act: "Show", isUrgent: true,
        does: () => {
          place.toTab("Pull requests");
          at.pulls.show(pull!.number, "checks");
        },
      }));
    if (at.slash.hasUnreadSide)
      all.push(this.item(`side ${here}`, {
        icon: "message-circle-question-mark", text: "Your side question has an answer", act: "Show", does: () => at.slash.showSide(), drop: () => at.slash.leavesSide(),
      }));
    return all;
  }

  private update(place: Place): Waiting[] {
    const { updates } = this;
    const { state } = updates;
    if (!state) return [];
    const { version } = state;
    const line = (text: string, act?: string, does = () => {}): Waiting[] =>
      [{ key: `update ${state.is}`, icon: state.is === "failed" ? "triangle-alert" : "download", text, ...(act ? { act } : {}), does, isUrgent: false, isNews: false, drop: () => updates.drop() }];
    switch (state.is) {
      case "found": return line(`Servo ${version} is available`, "Install", () => void updates.install());
      case "installing": return line(`Servo ${version} is being installed`);
      case "installed": return line(`Servo ${version} is installed`, "Restart", () => place.restarts());
      case "failed": return line(state.why, "Try again", () => void updates.install());
    }
  }

  private counted(at: Conversation, place: Place): Waiting[] {
    const { root } = at;
    const all: Waiting[] = [];
    if (this.news)
      all.push(this.item("automations", {
        icon: "calendar-clock", text: newsOf(this.news), act: "Show", isNews: true,
        does: () => place.toPage({ is: "automations" }),
        drop: () => {
          this.news = null;
          this.changed();
        },
      }));
    const { memories = 0, suggestions = 0 } = this.counts.get(root) ?? {};
    if (memories > (this.memories[root] ?? 0))
      all.push(this.item("memories", {
        icon: "brain", text: memories === 1 ? "1 memory to approve" : `${memories} memories to approve`, act: "Review", does: () => at.run("memory"),
        drop: () => {
          this.memories[root] = memories;
          this.changed();
        },
      }));
    if (suggestions > (kept()[root] ?? 0))
      all.push(this.item("suggestions", {
        icon: "lightbulb", text: "Servo’s self-improvement has some suggestions", act: "Review", does: () => at.run("reflect"),
        drop: () => {
          this.keeps(root, suggestions);
          this.changed();
        },
      }));
    return all;
  }
}

const nameIn = (at: Conversation) => at.session ?? "new";
/** A session that asks anew has waited since another time. */
const sessionKey = (it: { id: string; since?: number; used: number }) => `session ${it.id} ${it.since ?? it.used}`;
