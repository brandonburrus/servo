import type { Attachments } from "./attach";
import { Problem, type Server } from "./server";

/** Servo keeps no more. */
const MOST = 1000;

/** What the owner sent before, from any surface: the terminal has the same prompts. */
export class Prompts {
  /** The newest last. */
  private all: string[] = [];
  private added = 0;
  constructor(private readonly server: Server) {}

  /** Take in what was sent elsewhere. */
  read() {
    if (this.server.state.is !== "ready") return;
    const { added } = this;
    this.server.call("prompts.list", {}, (it) => {
      // An answer from before the last one was added does not have it.
      if (!(it instanceof Problem) && added === this.added) this.all = it.prompts;
    });
  }

  add(prompt: string) {
    const text = prompt.trimEnd();
    if (!text) return;
    this.added += 1;
    this.all = [...this.all.filter((it) => it !== text), text].slice(-MOST);
    // Without it, only finding this prompt again is lost. Other surfaces can have added some meanwhile.
    this.server.call("prompts.add", { text }, () => this.read());
  }

  /** The prompt before `text`, or after it. Without `text`, the newest. */
  beside(text: string | null, by: -1 | 1): string | null {
    if (text === null) return by < 0 ? (this.all.at(-1) ?? null) : null;
    // One that is gone was among the oldest.
    const at = Math.max(this.all.lastIndexOf(text), 0);
    return this.all[at + by] ?? null;
  }
}

/** A way through the prompts that is under way. */
export interface Recall {
  /** The prompt that it is at. */
  at: string;
  /** What was being typed when it began, which is after the newest prompt. */
  draft: string;
  attachments: Attachments;
}
