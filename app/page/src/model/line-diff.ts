import type * as Servo from "servo-protocol";

/** Texts that differ in more lines than this are shown as one change, since finding the least one would take too long. */
const DIFFERENT_MOST = 600;
/** As many unchanged lines stand beside a change. */
const BESIDE = 3;

type Step = Servo.Hunk["lines"][number];

/** How `before` becomes `after`: all lines, and the changes with the lines near them. */
export function hunkBetween(before: string[], after: string[]): { whole: Servo.Hunk; changed: Servo.Hunk[] } {
  // The end of the last line is no line.
  const [old, now] = [before, after].map((it) => (it.length && it.at(-1) === "" ? it.slice(0, -1) : it)) as [string[], string[]];
  const lines = allSteps(old, now);
  return { whole: { before: 1, after: 1, lines }, changed: near(lines) };
}

/** Lines that take the place of those from `from` to before `to`. */
export interface Change {
  from: number;
  to: number;
  lines: string[];
}

/** What to change in `old` so that it is `now`. */
export function changesOf(old: string[], now: string[]): Change[] {
  const found: Change[] = [];
  let [at, last]: [number, Change | null] = [0, null];
  for (const it of allSteps(old, now)) {
    if (it.side === "both") [at, last] = [at + 1, null];
    else {
      if (!last) found.push((last = { from: at, to: at, lines: [] }));
      if (it.side === "after") last.lines.push(it.text);
      else last.to = at += 1;
    }
  }
  return found;
}

/** `base` with what both changed in it, or `null` when they changed the same lines, or lines next to each other. */
export function joined(base: string[], mine: string[], theirs: string[]): string[] | null {
  const all = changesOf(base, mine);
  for (const it of changesOf(base, theirs)) {
    const beside = all.filter((own) => own.from <= it.to && it.from <= own.to);
    if (!beside.length) all.push(it);
    else if (beside.length > 1 || JSON.stringify(beside[0]) !== JSON.stringify(it)) return null;
  }
  const lines = [...base];
  for (const it of all.sort((a, b) => b.from - a.from)) lines.splice(it.from, it.to - it.from, ...it.lines);
  return lines;
}

function allSteps(old: string[], now: string[]): Step[] {
  let start = 0;
  while (start < old.length && start < now.length && old[start] === now[start]) start += 1;
  let end = 0;
  while (end < old.length - start && end < now.length - start && old.at(-1 - end) === now.at(-1 - end)) end += 1;
  const same = (it: string): Step => ({ side: "both", text: it });
  return [
    ...old.slice(0, start).map(same),
    ...steps(old.slice(start, old.length - end), now.slice(start, now.length - end)),
    ...old.slice(old.length - end).map(same),
  ];
}

/** The fewest lines that go and come, after Myers. */
function steps(old: string[], now: string[]): Step[] {
  const gone = old.map((text): Step => ({ side: "before", text }));
  const came = now.map((text): Step => ({ side: "after", text }));
  if (!old.length || !now.length) return [...gone, ...came];
  const most = Math.min(old.length + now.length, DIFFERENT_MOST);
  let ends = new Map<number, number>([[1, 0]]);
  const trail: Map<number, number>[] = [];
  for (let count = 0; count <= most; count += 1) {
    trail.push(ends);
    const next = new Map(ends);
    for (let k = -count; k <= count; k += 2) {
      const isDown = k === -count || (k !== count && (ends.get(k - 1) ?? -1) < (ends.get(k + 1) ?? -1));
      let x = isDown ? (ends.get(k + 1) ?? 0) : (ends.get(k - 1) ?? 0) + 1;
      while (x < old.length && x - k < now.length && x - k >= 0 && old[x] === now[x - k]) x += 1;
      next.set(k, x);
      if (x >= old.length && x - k >= now.length) return back(old, now, trail, count);
    }
    ends = next;
  }
  return [...gone, ...came];
}

function back(old: string[], now: string[], trail: Map<number, number>[], count: number): Step[] {
  const found: Step[] = [];
  let [x, y] = [old.length, now.length];
  for (let step = count; step >= 0; step -= 1) {
    const ends = trail[step]!;
    const k = x - y;
    const isDown = k === -step || (k !== step && (ends.get(k - 1) ?? -1) < (ends.get(k + 1) ?? -1));
    const fromX = step === 0 ? 0 : ends.get(isDown ? k + 1 : k - 1) ?? 0;
    const fromY = step === 0 ? 0 : fromX - (isDown ? k + 1 : k - 1);
    while (x > fromX && y > fromY && old[x - 1] === now[y - 1]) {
      found.push({ side: "both", text: old[x - 1]! });
      x -= 1;
      y -= 1;
    }
    if (step === 0) break;
    if (isDown) found.push({ side: "after", text: now[y - 1]! });
    else found.push({ side: "before", text: old[x - 1]! });
    [x, y] = [fromX, fromY];
  }
  return found.reverse();
}

function near(lines: Step[]): Servo.Hunk[] {
  const hunks: Servo.Hunk[] = [];
  let [before, after, last] = [1, 1, -Infinity];
  const at = lines.map((it) => {
    const here = { before, after };
    if (it.side !== "after") before += 1;
    if (it.side !== "before") after += 1;
    return here;
  });
  lines.forEach((it, index) => {
    if (it.side === "both") return;
    const from = Math.max(0, index - BESIDE, last + 1);
    const to = Math.min(lines.length - 1, index + BESIDE);
    const isNext = from === last + 1 && hunks.length > 0;
    if (!isNext) hunks.push({ ...at[from]!, lines: [] });
    hunks.at(-1)!.lines.push(...lines.slice(from, to + 1));
    last = to;
  });
  return hunks;
}
