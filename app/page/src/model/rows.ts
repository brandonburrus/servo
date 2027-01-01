import type * as Servo from "servo-protocol";
import { BLOCK_PLACES } from "servo-protocol";
import { type Edited, editOf } from "./command-edits";
import { type Step, Steps } from "./pace";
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
  /** Whether it is the one line for what goes on now, which stays while the steps in it change. */
  isNow: boolean;
  /** Changes with everything that is drawn. */
  revision: string;
  /** What a thought that goes on is at. */
  line?: string | undefined;
} & (
  | { kind: "block"; block: Servo.Block; isOpen: boolean; isInside: boolean; edited?: Edited | undefined }
  | { kind: "fold"; fold: Fold }
);

/** Finished work next to each other, on one line until it is opened. */
export interface Fold {
  line: string;
  /** The same by kind of work, each of which has its icon. */
  parts: Words.Part[];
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
  /** Whether it came while the app looked on, so that it shows for a moment also when it is over already. */
  isFresh?: boolean;
  /** What it changed in files, once that is known. */
  edited?: Edited | undefined;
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

/** Whether it is a step of the work, also one that failed, which Servo leaves out of a fold in the terminal. */
const isStep = (block: Servo.Block): boolean => block.kind === "command" || (block.kind !== "shell" && (block.folds ?? false));

/** Whether it goes into the line of the work around it. */
export function isFolded(block: Servo.Block): boolean {
  if (block.state === "live") return false;
  // The command that was allowed is there itself.
  if (block.kind === "permission" || block.kind === "sandbox" || block.kind === "grant")
    return block.answer != null && block.answer !== "deny";
  // What the owner ran themselves is part of the conversation.
  return block.kind === "question" || isStep(block);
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

/** What it adds to the line of its fold. Servo counts no command that failed, since the terminal shows it beside the fold. */
function countsOf(block: Servo.Block): Servo.Counts {
  const counts = block.counts ?? {};
  const isCounted = block.kind !== "command" || (block.ran !== "failed" && block.ran !== "stopped") || Words.parts(counts).length > 0;
  return isCounted ? counts : { ...counts, commands: 1 };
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
    id: idOf(held.order, isFold), order: held.order, last: held.order, isFold, isNow: false,
    revision: `${held.revision}${isOpen ? "o" : ""}${isInside ? "i" : ""}`,
    kind: "block", block: shownOf(held), isOpen, isInside, line: held.line, edited: held.edited,
  };
}

/** How many of the last blocks can have a step that goes on. */
const BACK = 200;

/**
 * The step to show of `blocks`: the command that runs, or the newest. It is null when there is something to read instead.
 * `stays` is whether the one that shows can go on to until then. What is over does not show a second time.
 */
export function stepOf(blocks: readonly Held[], { shown, last }: Steps): { step: Step | null; stays: boolean } {
  let running: Step | null = null;
  let newest: Step | null = null;
  let stays = false;
  // What is over shows no longer once there is anything to read after it.
  let isRead = false;
  for (let at = blocks.length - 1; at >= Math.max(0, blocks.length - BACK); at -= 1) {
    const { block, order, isFresh } = blocks[at]!;
    if (block.kind === "turn_end") break;
    if (waits(block) || (isShown(block) && !isStep(block) && !isFolded(block))) {
      isRead = true;
      continue;
    }
    if (!isStep(block) || !isShown(block)) continue;
    const isLive = block.state === "live";
    if (isRead && !isLive) continue;
    if (order === shown) stays = true;
    if (block.kind === "command" && block.ran === "running" && isLive) running ??= { order, lasts: 0 };
    if (newest) continue;
    const isNew = isLive ? !(block.kind === "command" && block.ran === "waiting") : isFresh && order > last && block.kind === "command";
    if (!isNew && order !== shown) continue;
    const isWritten = block.kind === "command" && block.ran === "writing";
    newest = { order, lasts: !isLive ? 0 : isWritten ? Steps.writing : block.kind === "thought" ? Steps.thought : 0 };
  }
  return { step: running ?? newest, stays };
}

/** The rows for `blocks`, oldest first. `open` has what the owner opened. */
export function rowsOf(
  blocks: Held[], open: Set<string>, steps: Steps | null, detail: Detail,
): Row[] {
  const now = steps?.shown ?? null;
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
    const counts = done.reduce<Servo.Counts>((all, it) => sum(all, countsOf(it.block)), {});
    const refused = done.filter(({ block }) => block.kind === "command" && block.ran === "refused").length;
    // A question that no command asked is in no count.
    const asked = done.filter((it) => it.block.kind === "question").length;
    if (asked > (counts.questions ?? 0)) counts.questions = asked;
    const edit = editOf(done.flatMap((it) => it.edited ?? []));
    const times = done.map((it) => tookOf(it.block)).filter((it) => it !== null);
    rows.push({
      id: idOf(first.order, true), order: first.order, last: done.at(-1)!.order, isFold: true, isNow: false,
      revision: `${isOpen ? "o" : ""}${done.map((it) => it.revision).join()}`,
      kind: "fold",
      fold: {
        line: Words.folded(counts) || first.block.text, parts: [...Words.parts(counts), ...(refused ? [Words.refused(refused)] : []), ...(edit ? [Words.edited(edit)] : [])],
        tookMs: times.length ? times.reduce((a, b) => a + b, 0) : null, isOpen,
      },
    });
    if (isOpen) for (const it of done) rows.push(rowOf(it, open, detail, true));
  };
  for (const held of blocks) {
    if (!isShown(held.block)) continue;
    if (held.order === now) {
      close();
      rows.push({ ...rowOf(held, open, detail, false), isNow: true });
      continue;
    }
    // Its card says what it is, until it is answered.
    if (held.block.kind === "command" && held.block.ran === "waiting") continue;
    const folded = isFolded(held.block);
    // It takes its turn in the line for what goes on.
    if (steps && ((held.block.state === "live" && isStep(held.block)) || (now !== null && held.order > now && folded))) continue;
    if (folded && !detail.folds) {
      // What was allowed is there as its command.
      if (!("answer" in held.block)) rows.push(rowOf(held, open, detail, false));
    } else if (folded) {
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
  const joins = !!row && (row.isFold || (row.kind === "block" && (isStep(row.block) || isFolded(row.block))));
  return joins && rows[at - 1]?.isFold ? at - 1 : at;
}

/** A message as its sender typed it. A skill's command sends the words of the skill, which nobody typed. */
export function typedIn(message: string): string {
  const skill = /^<skill name="([^"]+)">\n[\s\S]*?\n<\/skill>(?:\n\nARGUMENTS: ([\s\S]*))?$/u.exec(message);
  return skill ? `/${skill[1]}${skill[2] ? ` ${skill[2]}` : ""}` : message;
}
