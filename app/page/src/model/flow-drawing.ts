import type * as Servo from "servo-protocol";
import { type Sign, signOf, topsOf } from "./flow-run";

/** A step in the drawing. */
export interface Box { name: string; note: string; kind: Servo.WorkflowStepKind; sign?: Sign; id?: string | undefined; /** The others that it stands for. */ also?: string[] }
/** What stands in a row from left to right: a step, or a group with a row for each that runs at the same time. */
export type Part = { box: Box } | { name: string; note: string; rows: Box[][]; repeats: boolean; sign?: Sign };

/** How large everything is, in pixels. */
export interface Sizes { box: [width: number, height: number]; gap: number; between: number; pad: number; head: number }
export const SIZES = {
  page: { box: [140, 48], gap: 38, between: 10, pad: 16, head: 30 },
  card: { box: [90, 34], gap: 24, between: 10, pad: 10, head: 28 },
  run: { box: [126, 46], gap: 26, between: 12, pad: 14, head: 30 },
} as const satisfies Record<string, Sizes>;

interface Place { left: number; top: number; width: number; height: number }
export interface Drawing {
  width: number; height: number;
  boxes: { box: Box; at: Place }[];
  groups: { name: string; note: string; at: Place }[];
  /** The line and the head of each arrow. `isDone` is what came before it. */
  arrows: { line: string; head: string; isDone: boolean }[];
}
/** What the group has under it when it runs again, for the way back. */
const BACK = 20;

/** Place `parts` from left to right. The rows of a group stand below each other, and one line goes through the middle of it all. */
export function drawn(parts: Part[], { box: [wide, high], gap, between, pad, head }: Sizes): Drawing {
  const sizes = parts.map((it) => {
    if ("box" in it) return { width: wide, up: high / 2, down: high / 2, body: high };
    const most = Math.max(1, ...it.rows.map((row) => row.length));
    const count = Math.max(1, it.rows.length);
    const body = count * high + (count - 1) * between;
    return { width: most * wide + (most - 1) * gap + 2 * pad, up: body / 2 + head, down: body / 2 + pad + (it.repeats ? BACK : 0), body };
  });
  const middle = Math.max(0, ...sizes.map((it) => it.up));
  const all: Drawing = { width: 0, height: middle + Math.max(0, ...sizes.map((it) => it.down)), boxes: [], groups: [], arrows: [] };
  const arrow = (from: number, to: number, y: number, isDone: boolean) =>
    all.arrows.push({ line: `M${from + 3} ${y}H${to - 8}`, head: `M${to - 2} ${y}l-7 -4v8z`, isDone });
  const put = (box: Box, left: number, y: number) => all.boxes.push({ box, at: { left, top: y - high / 2, width: wide, height: high } });
  let x = 0;
  parts.forEach((it, n) => {
    const size = sizes[n]!;
    const before = parts[n - 1];
    if (before) arrow(x - gap, x, middle, ("box" in before ? before.box.sign : before.sign) === "ok");
    if ("box" in it) put(it.box, x, middle);
    else {
      all.groups.push({ name: it.name, note: it.note, at: { left: x, top: middle - size.up, width: size.width, height: size.up + size.down } });
      it.rows.forEach((row, r) => {
        const y = middle - size.body / 2 + high / 2 + r * (high + between);
        row.forEach((box, c) => {
          const left = x + pad + c * (wide + gap);
          if (c) arrow(left - gap, left, y, row[c - 1]!.sign === "ok");
          put(box, left, y);
        });
        if (it.repeats && r === it.rows.length - 1) {
          const to = x + pad + wide / 2;
          const from = to + (row.length - 1) * (wide + gap);
          const y1 = y + high / 2;
          // One step that runs again goes back to itself.
          const start = from === to ? from + 24 : from;
          const end = from === to ? to - 24 : to;
          all.arrows.push({ line: `M${start} ${y1 + 3}v5a8 8 0 0 1 -8 8H${end + 8}a8 8 0 0 1 -8 -8`, head: `M${end} ${y1 + 2}l-4 7h8z`, isDone: false });
        }
      });
    }
    x += size.width + gap;
  });
  all.width = Math.max(0, x - gap);
  return all;
}

const KINDS: Record<string, string> = { agent: "Agent", command: "Command", ask: "Asks you", workflow: "Workflow" };
export const kindName = (kind: Servo.WorkflowStepKind) => KINDS[kind] ?? "Step";
const boxOf = (it: Servo.PlannedStep): Box => ({ name: it.name, note: kindName(it.kind), kind: it.kind });
const noteOf = (it: Servo.PlannedStep) => it.each ? `each ${it.each}` : it.kind === "together" ? "at the same time" : it.notes?.[0]?.toLowerCase() ?? "";

/** Each step with what stands below it. */
interface Tree<T> { it: T; inside: Tree<T>[] }
function treeOf<T extends { depth: number }>(all: T[]): Tree<T>[] {
  const roots: Tree<T>[] = [];
  const open: Tree<T>[] = [];
  for (const it of all) {
    open.length = Math.min(open.length, it.depth);
    const one = { it, inside: [] };
    (open.at(-1)?.inside ?? roots).push(one);
    open.push(one);
  }
  return roots;
}
/** The steps in it that do something themselves, one after another. */
const leaves = <T>(all: Tree<T>[]): T[] => all.flatMap((it) => (it.inside.length ? leaves(it.inside) : [it.it]));

/** The steps of a workflow as its file has them. */
export const planOf = (plan: Servo.PlannedStep[]): Part[] => treeOf(plan).map((top): Part => {
  const { it, inside } = top;
  if (!inside.length) return it.each || it.repeats ? { name: it.name, note: noteOf(it), rows: [[boxOf(it)]], repeats: !!it.repeats } : { box: boxOf(it) };
  const rows = it.kind === "together" ? inside.map((one) => leaves([one])) : [leaves(inside)];
  return { name: it.name, note: noteOf(it), rows: rows.map((row) => row.map(boxOf)), repeats: !!it.repeats };
});

/** What the lines of a start say of its steps, as `outline` in the workflows plugin writes them: `  Test: for each file in Find, runs make test`. */
export const linesOf = (lines: string[]): Part[] => planOf(lines.map((line, n): Servo.PlannedStep => {
  const [, space = "", name = "", said = ""] = /^( *)([^:]*)(?:: (.*))?$/su.exec(line) ?? [];
  const depth = space.length / 2;
  const next = lines[n + 1];
  const hasSteps = next !== undefined && /^ */u.exec(next)![0].length / 2 > depth;
  const notes = said ? said.split(", ") : [];
  const has = (note: RegExp) => notes.some((it) => note.test(it));
  const each = /^for each (?!of )(.+?) in /u.exec(said)?.[1] ?? (/^for each of /u.test(said) ? "one" : null);
  const kind = has(/^in parallel$/u) ? "together" : hasSteps ? "group" : has(/^asks you$/u) ? "ask" : has(/^runs /u) ? "command" : has(/^the workflow /u) ? "workflow" : "agent";
  return { depth, name, kind, notes: hasSteps ? notes : [], ...(each ? { each } : {}), repeats: has(/^(up to )?\S+ times$/u) };
}));

/** The commands that the lines of a start say it runs, with what runs each. */
export const commandsOf = (lines: string[]) => lines.flatMap((line) => {
  const [, name = "", said = ""] = /^ *([^:]*): (.*)$/su.exec(line) ?? [];
  const text = /(?:^|, )runs (.+)$/su.exec(said)?.[1] ?? /(?:^|, )(.+) starts up to \S+ steps/su.exec(said)?.[1];
  return text ? [{ name, text: text.replace(/, under a condition$/u, "") }] : [];
});

const SAYS: Record<Sign, string> = { ok: "Done", live: "Working", wait: "Waits", bad: "Failed", need: "Asks you", off: "Skipped" };
export const signName = (it: Servo.RunStep) => (it.state === "interrupted" ? "Interrupted" : it.state === "left_out" ? "Left out" : SAYS[signOf(it)]);

/** A run as it stands. What has not started is drawn from the plan. */
export function runOf(run: Servo.WorkflowRun): Part[] {
  const plan = planOf(run.plan);
  return topsOf(run.steps).map((top, n): Part => {
    const { step, inside, sign } = top;
    const planned = plan[n];
    const box = (it: Servo.RunStep, note = ""): Box => ({
      name: it.many ? `${it.many} more` : it.name, note: note || (it.many ? it.name : signOf(it) === "wait" && it.kind === "ask" ? kindName(it.kind) : signName(it)), kind: it.kind, sign: signOf(it), id: it.id ?? undefined,
    });
    if (!inside.length) {
      if (!planned || "box" in planned) return { box: { ...box(step), sign } };
      return { ...planned, sign, rows: planned.rows.map((row) => row.map((it) => ({ ...it, sign: sign === "live" ? "wait" : sign }))) };
    }
    const trees = treeOf(inside.map((it) => ({ ...it, depth: it.depth - 1 })));
    const done = step.entries ? `, ${step.entries.ended} of ${step.entries.all} done` : "";
    const isInRows = !!step.entries || step.kind === "together";
    // What an early end left out never came to be, so all of it is one box.
    const left = step.entries ? trees.filter((one) => leaves([one]).every((it) => it.state === "left_out")) : [];
    const isMany = left.length > 1;
    const rows = isInRows ? trees.filter((one) => !isMany || !left.includes(one)).map((one) => leaves([one]).map((it) => box(it, step.entries ? one.it.input ?? "" : ""))) : [leaves(trees).map((it) => box(it))];
    if (isMany) rows.push([{ name: `${left.reduce((sum, { it }) => sum + (it.many ?? 1), 0)} more`, note: "Left out", kind: step.kind, sign: "off" }]);
    const isBack = !!planned && "rows" in planned && planned.repeats;
    return { name: step.name, note: `${planned && "rows" in planned ? planned.note : ""}${done}`.replace(/^, /u, ""), rows, repeats: isBack && !isInRows, sign };
  });
}

/** The same for a narrow place: the steps that run for each of several entries stand there once, for all of them. */
export function briefOf(run: Servo.WorkflowRun): Part[] {
  const plan = planOf(run.plan);
  const parts = runOf(run);
  return topsOf(run.steps).map(({ step, inside }, n): Part => {
    const part = parts[n]!;
    const planned = plan[n];
    if (!step.entries || "box" in part) return part;
    const note = `${step.entries.ended} of ${step.entries.all}`;
    const [steps = []] = planned && "rows" in planned ? planned.rows : [];
    const all = leaves(treeOf(inside.map((it) => ({ ...it, depth: it.depth - 1 }))));
    const { ended, all: count } = step.entries;
    const isAll = !["live", "wait"].includes(signOf(step));
    const row = steps.map((box): Box => {
      const own = all.filter((it) => it.name === box.name && it.id != null);
      const by = (...signs: Sign[]) => own.findLast((it) => signs.includes(signOf(it)));
      const now = by("bad") ?? by("need") ?? by("live");
      const at = now ?? by("ok") ?? own.at(-1);
      // A group that is over has no step that still waits, however many of its entries were left out.
      if (isAll && !now && !by("ok")) return { ...box, sign: "off", id: at?.id ?? undefined, also: own.flatMap((it) => it.id ?? []) };
      const isOver = own.length > 0 && (isAll || ended === count || own.filter((it) => ["ok", "off"].includes(signOf(it))).length === count);
      const sign = now ? signOf(now) : isOver ? signOf(at!) : "wait";
      return { ...box, sign, id: at?.id ?? undefined, also: own.flatMap((it) => (it.id ? [it.id] : [])) };
    });
    return row.length ? { ...part, note, rows: [row] } : part;
  });
}
