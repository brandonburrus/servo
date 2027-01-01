import type * as Servo from "servo-protocol";
import { BLOCK_PLACES } from "servo-protocol";
import type { Commands } from "./pace";
import { planLine } from "./review";
import * as Words from "./words";

/** One row of the conversation. */
export type Row = {
  id: string;
  /** Where the block stands, or the first block of a fold. */
  order: number;
  /** Where the newest block in it stands. */
  last: number;
  /** Whether it stands for finished work, which can be a single block. */
  isFold: boolean;
  /** Changes with everything that is drawn. */
  revision: string;
  /** What a thought that goes on is at. */
  line?: string | undefined;
} & (
  | { kind: "block"; block: Servo.Block; isOpen: boolean; isInside: boolean }
  | { kind: "fold"; fold: Fold }
);

/** Finished work next to each other, on one line until it is opened. */
export interface Fold {
  line: string;
  /** What the line says first. */
  kind: Words.Kind;
  tookMs: number | null;
  isOpen: boolean;
}

/** How much of a conversation shows, which the owner sets under `app` in the config. */
export interface Detail {
  commands: Servo.CommandLevel;
  folds: boolean;
}

/** A block as the app holds it. */
export interface Held {
  block: Servo.Block;
  order: number;
  revision: number;
  /** How many characters at its end are not shown yet. */
  behind: number;
  line?: string | undefined;
}

/** `<seq>.<place>` as one number. */
export function orderOf(id: Servo.BlockId): number | null {
  const found = /^(\d+)\.(\d+)$/.exec(id);
  return found ? Number(found[1]) * BLOCK_PLACES + Number(found[2]) : null;
}

/** The last order that a block of the event `seq` can have. */
export const lastOf = (seq: number) => (seq + 1) * BLOCK_PLACES - 1;

const blank = (text: string) => !text.trim();

/** Whether it waits for the owner, who answers it on a card. */
export function waits(block: Servo.Block): boolean {
  if (block.state !== "live") return false;
  switch (block.kind) {
    case "question": return block.outcome == null;
    case "permission":
    case "sandbox":
    case "grant": return block.answer == null;
    default: return false;
  }
}

export function isShown(block: Servo.Block): boolean {
  if (waits(block)) return false;
  // One that was just answered would show for a moment beside the command that it allowed.
  if (block.state === "live" && "answer" in block && block.answer !== "deny") return false;
  // A reply that only calls commands has no words.
  if (block.kind === "reply") return !blank(block.markdown) || block.cut != null;
  if (block.kind === "thought")
    return block.state === "live" || block.took_ms != null || !blank(block.markdown);
  return true;
}

/** Whether it goes into the line of the work around it. */
export function isFolded(block: Servo.Block): boolean {
  if (block.state === "live") return false;
  // The command that was allowed is there itself.
  if (block.kind === "permission" || block.kind === "sandbox" || block.kind === "grant")
    return block.answer != null && block.answer !== "deny";
  // What the owner ran themselves is part of the conversation.
  return block.kind !== "shell" && (block.folds ?? false);
}

export const tookOf = (block: Servo.Block): number | null =>
  block.kind === "thought" || block.kind === "command" || block.kind === "shell" || block.kind === "agent"
    ? (block.took_ms ?? null)
    : null;

/** What it is, when it is work. */
export function kindOf(block: Servo.Block): Words.Kind | null {
  const first = block.counts && Words.parts(block.counts)[0];
  if (first) return first.kind;
  switch (block.kind) {
    case "command": return block.ran === "job" ? "job" : "command";
    case "shell": return "command";
    case "thought":
    case "agent":
    case "skill":
    case "question":
    case "hook": return block.kind;
    default: return null;
  }
}

/** Whether a click has anything more to show of it. */
export function opens(block: Servo.Block): boolean {
  switch (block.kind) {
    case "command":
    case "shell":
    case "hook":
    case "outside": return true;
    case "thought":
    case "agent": return !blank(block.markdown);
    // The owner's notes. What a line warns of is never hidden.
    case "note": return !!block.plan && !["mode", "not_enforced", "proposed"].includes(block.plan) && !blank(planLine(block.text).below);
    default: return false;
  }
}

function sum(one: Servo.Counts, other: Servo.Counts): Servo.Counts {
  const out: Record<string, unknown> = { ...one };
  for (const [name, value] of Object.entries(other)) {
    if (typeof value === "number") out[name] = ((out[name] as number) ?? 0) + value;
    else if (value) out[name] = sum((out[name] ?? {}) as Servo.Counts, value as Servo.Counts);
  }
  return out as Servo.Counts;
}

/** The block as it is shown. */
function shownOf(held: Held): Servo.Block {
  if (held.behind <= 0 || held.block.kind !== "reply") return held.block;
  const { markdown } = held.block;
  const shown = markdown.slice(0, Math.max(markdown.length - held.behind, 0));
  // Half of an emoji is a character that nobody wrote.
  return { ...held.block, markdown: shown.replace(/[\uD800-\uDBFF]$/, "") };
}

export const idOf = (order: number, isFold: boolean) => `${isFold ? "f" : "b"}${order}`;

export function rowOf(held: Held, open: Set<string>, detail: Detail, isInside: boolean): Row {
  let isOpen = open.has(idOf(held.order, false));
  // Its output is there until it is closed.
  if ((held.block.kind === "command" || held.block.kind === "shell") && detail.commands === "output")
    isOpen = !isOpen;
  return single(held, isOpen, isInside, false);
}

function single(held: Held, isOpen: boolean, isInside: boolean, isFold: boolean): Row {
  return {
    id: idOf(held.order, isFold), order: held.order, last: held.order, isFold,
    revision: `${held.revision}${isOpen ? "o" : ""}${isInside ? "i" : ""}`,
    kind: "block", block: shownOf(held), isOpen, isInside, line: held.line,
  };
}

/** The rows for `blocks`, oldest first. `open` has what the owner opened. */
export function rowsOf(
  blocks: Held[], open: Set<string>, commands: Commands | null, detail: Detail,
): Row[] {
  const rows: Row[] = [];
  let run: Held[] = [];
  const close = () => {
    const done = run;
    run = [];
    const first = done[0];
    // What was allowed is in the line of its command, and says nothing before that has ended.
    if (!first || done.every((it) => "answer" in it.block)) return;
    // It grows at both ends, so it is open when any of it was opened.
    const isOpen = open.size > 0 && done.some((it) => open.has(idOf(it.order, true)));
    if (done.length === 1) {
      // A line about it that opens to the same line says nothing more.
      rows.push(single(first, isOpen, false, true));
      return;
    }
    const counts = done.reduce<Servo.Counts>((all, it) => sum(all, it.block.counts ?? {}), {});
    const times = done.map((it) => tookOf(it.block)).filter((it) => it !== null);
    rows.push({
      id: idOf(first.order, true), order: first.order, last: done.at(-1)!.order, isFold: true,
      revision: `${isOpen ? "o" : ""}${done.map((it) => it.revision).join()}`,
      kind: "fold",
      fold: {
        line: Words.folded(counts) || first.block.text, kind: Words.parts(counts)[0]?.kind ?? "command",
        tookMs: times.length ? times.reduce((a, b) => a + b, 0) : null, isOpen,
      },
    });
    if (isOpen) for (const it of done) rows.push(rowOf(it, open, detail, true));
  };
  for (const held of blocks) {
    if (!isShown(held.block) || commands?.waiting.has(held.order)) continue;
    // Its card says what it is, until it is answered.
    if (held.block.kind === "command" && held.block.ran === "waiting") continue;
    const folded = isFolded(held.block);
    if (folded && !detail.folds) {
      if (held.block.folds) rows.push(rowOf(held, open, detail, false));
    } else if (folded && held.order !== commands?.shown) {
      run.push(held);
    } else {
      close();
      rows.push(rowOf(held, open, detail, false));
    }
  }
  close();
  return rows;
}

/**
 * The first of `rows` with anything newer than `newest`, or -1. Work that goes on right after a fold
 * goes into it when it is done, so the fold counts already, and the place stays the same.
 */
export function firstNewer(rows: Row[], newest: number): number {
  const at = rows.findIndex((it) => it.last > newest);
  const row = rows[at];
  const joins = !!row && (row.isFold || (row.kind === "block" && !!row.block.folds));
  return joins && rows[at - 1]?.isFold ? at - 1 : at;
}

/** A message as its sender typed it. A skill's command sends the words of the skill, which nobody typed. */
export function typedIn(message: string): string {
  const skill = /^<skill name="([^"]+)">\n[\s\S]*?\n<\/skill>(?:\n\nARGUMENTS: ([\s\S]*))?$/u.exec(message);
  return skill ? `/${skill[1]}${skill[2] ? ` ${skill[2]}` : ""}` : message;
}
