import type * as Servo from "servo-protocol";
import type { Ask } from "./ask";
import { failedBy } from "./failed";
import { type Brief, type Details, briefly } from "./manage";
import { spelled } from "./seen";
import type { Desk } from "./desk";
import { GOAL, type Item, NEED, calls } from "./sidebar";
import { sentence } from "./words";

/** What a session calls its owner for. Each kind has a look of its own, and only the last two are trouble. */
export type CallKind = "question" | "plan" | "permission" | "warning" | "error";

/** The card of a session that calls its owner. It says only what it is about, and the session has the rest. */
export interface Call {
  kind: CallKind;
  title: string;
  /** What can be answered on the card. */
  brief?: Brief;
  /** What a click on it leads to, or that its turn can be tried again right there. */
  does: "open" | "pull" | "retry";
}

/** What it can wait for. The others say that it stopped. */
export type AskKind = Exclude<CallKind, "warning" | "error">;
const KINDS: Record<string, AskKind> = { permission: "permission", keychain: "permission", "a plan to approve": "plan" };

/** What a session waits for, by the line of its event, and by what it asks once that is known. */
export const kindOf = (event: string | undefined, ask: Ask | null = null): AskKind =>
  KINDS[event?.startsWith(NEED) ? event.slice(NEED.length) : ""] ?? (ask && !ask.question ? "permission" : "question");

const shown = (text: string) => sentence(spelled(text));
/** What the newest line of the session that begins with `start` goes on with. */
const after = (blocks: Servo.Block[], start: string) => blocks.findLast((it) => it.text.startsWith(start))?.text.slice(start.length).trim();

/** What `item` calls the owner for, as far as it is known by now, or null when it doesn't. */
export const callIn = (desk: Pick<Desk, "manage" | "row">, item: Item): Call | null =>
  calls(item) ? callOf(item, desk.manage.known(item.id), desk.row(item.id)?.running?.event?.line) : null;

export function callOf(item: Item, details: Details | null, event: string | undefined): Call {
  const blocks = details?.blocks ?? [];
  if (item.mark === "failed") {
    const failure = blocks.findLast((it) => it.kind === "failure");
    const canRetry = failure && failedBy(failure, failure.order).remedies[0] === "tryAgain";
    return {
      kind: "error", title: failure ? shown(failure.text) : "It stopped with an error",
      does: canRetry ? "retry" : "open",
    };
  }
  if (item.mark === "paused") {
    if (item.line === GOAL) return { kind: "question", title: shown(after(blocks, "Goal needs input:") || "The goal needs input"), does: "open" };
    return { kind: "warning", title: "Auto-Merge is paused", does: item.pull ? "pull" : "open" };
  }
  const ask = details?.ask ?? null;
  const need = event?.startsWith(NEED) ? event.slice(NEED.length) : "";
  const plan = details?.plan;
  if (plan) return { kind: "plan", title: shown(plan.title || "A plan to approve"), does: "open" };
  if (!ask) {
    const line = item.line && !item.line.startsWith(NEED) ? item.line : need === "keychain" ? "The keychain is locked" : "Needs you";
    return { kind: kindOf(event), title: shown(line), does: "open" };
  }
  const brief = briefly(ask);
  if (ask.question) return { kind: "question", title: ask.title, does: "open", ...(brief ? { brief } : {}) };
  // The card doesn't show what it would allow, so it is answered in the session.
  return { kind: "permission", title: ask.title, does: "open" };
}
