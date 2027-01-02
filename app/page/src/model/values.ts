/** The rows of a file with values between commas, and what a table does with them. */
export interface Sheet {
  head: string[];
  rows: Row[];
  /** What stands between two values. */
  by: string;
  /** There are more rows than were read. */
  isCut: boolean;
}
export interface Row {
  cells: string[];
  /** The line of the file that it begins in, or its number. */
  n: number;
}

export const ROWS_MOST = 200_000;
/** More than these in one row are no table anybody reads. */
const COLUMNS_MOST = 500;

/** What stands between the values: the sign that parts the first lines into the most parts, each into as many. */
function separatorOf(text: string, isTabs: boolean): string {
  if (isTabs) return "\t";
  const lines = text.slice(0, 20_000).split(/\r?\n|\r/).filter((it) => it.trim()).slice(0, 10).map((it) => it.replace(/"(?:[^"]|"")*"/g, ""));
  const score = (by: string) => {
    const counts = lines.map((it) => it.split(by).length);
    return counts[0]! > 1 ? counts[0]! * (counts.every((it) => it === counts[0]) ? 100 : 1) : 0;
  };
  return [",", ";", "\t", "|"].reduce((best, it) => (score(it) > score(best) ? it : best));
}

export function sheetOf(text: string, isTabs = false): Sheet {
  const by = separatorOf(text, isTabs);
  const rows: Row[] = [];
  let cells: string[] = [];
  let [at, line, begins] = [text.startsWith("\ufeff") ? 1 : 0, 1, 1];
  let isCut = false;
  const ends = () => {
    if (cells.length > 1 || cells[0]!.trim()) rows.push({ cells, n: begins });
    cells = [];
  };
  while (at < text.length) {
    if (rows.length > ROWS_MOST) {
      isCut = true;
      break;
    }
    let cell = "";
    let end = at;
    if (text[at] === '"') {
      // Quotes around a value, in which two of them are one.
      for (let from = at + 1; ;) {
        const quote = text.indexOf('"', from);
        if (quote < 0) {
          cell += text.slice(from);
          end = text.length;
          break;
        }
        cell += text.slice(from, quote);
        end = quote + 1;
        if (text[end] !== '"') break;
        cell += '"';
        from = end + 1;
      }
      for (let n = cell.indexOf("\n"); n >= 0; n = cell.indexOf("\n", n + 1)) line += 1;
    }
    let to = end;
    while (to < text.length && text[to] !== by && text[to] !== "\n" && text[to] !== "\r") to += 1;
    if (cells.length < COLUMNS_MOST) cells.push(cell + text.slice(end, to));
    at = to;
    if (text[at] === by) {
      at += 1;
      // A value that is not there stands after the last sign, too.
      if (at === text.length) cells.push("");
      else continue;
    }
    if (text[at] === "\r" && text[at + 1] === "\n") at += 1;
    at += 1;
    ends();
    line += 1;
    begins = line;
  }
  if (cells.length) ends();
  const [first, ...rest] = rows;
  const width = rows.slice(0, 1000).reduce((most, it) => Math.max(most, it.cells.length), 0);
  const head = Array.from({ length: width }, (_, n) => first?.cells[n]?.trim() || `Column ${n + 1}`);
  return { head, rows: rest, by, isCut };
}

/** A number as programs write one. What people write, such as "1,200", stays a word. */
export const isNumber = (it: string) => /^\s*[-+]?(?:\d+\.?\d*|\.\d+)(?:[eE][-+]?\d+)?\s*$/.test(it);
/** Whether each column has numbers. A few first rows say so. */
export const numbersIn = (head: string[], rows: Row[]): boolean[] => {
  const some = rows.slice(0, 200);
  return head.map((_, n) => {
    const all = some.map((it) => it.cells[n] ?? "").filter((it) => it.trim());
    return all.length > 0 && all.every(isNumber);
  });
};

const words = new Intl.Collator(undefined, { numeric: true, sensitivity: "base" });
/** The rows that have `typed` somewhere, in the order of a column or in their own. Empty values are last both ways. */
export function seen(rows: Row[], typed: string, sort: { at: number; isDown: boolean } | null, isNumbers: boolean): Row[] {
  const sought = typed.trim().toLowerCase();
  const own = sought ? rows.filter((it) => it.cells.some((one) => one.toLowerCase().includes(sought))) : rows;
  if (!sort) return own;
  const { at, isDown } = sort;
  const sign = isDown ? -1 : 1;
  return own.map((it) => ({ it, by: it.cells[at]?.trim() ?? "" })).sort((a, b) => {
    if (!a.by || !b.by) return Number(!a.by) - Number(!b.by);
    return sign * (isNumbers && isNumber(a.by) && isNumber(b.by) ? Number(a.by) - Number(b.by) : words.compare(a.by, b.by));
  }).map((one) => one.it);
}

/** What changed in a table: the rows around it, and each value that is another. */
export type Change =
  | { is: "same" | "new" | "gone"; n: number; cells: string[] }
  | { is: "other"; n: number; cells: (string | [was: string, is: string])[] }
  | { is: "gap"; count: number };
export interface SheetChange {
  head: { name: string; is: "same" | "new" | "gone" }[];
  rows: Change[];
  counts: { other: number; new: number; gone: number };
}
/** So many unchanged rows show around a changed one. */
const AROUND = 2;
/** More rows than these are compared by their lines only. */
const COMPARED_MOST = 50_000;

/** Nothing when they can't be compared row by row in a short time. */
export function changesIn(before: Sheet, after: Sheet): SheetChange | null {
  if (before.isCut || after.isCut || before.rows.length > COMPARED_MOST || after.rows.length > COMPARED_MOST) return null;
  // Columns go by their name.
  const head: SheetChange["head"] = [];
  const places: [was: number, is: number][] = [];
  const left = new Set(before.head.keys());
  for (const [n, name] of after.head.entries()) {
    const was = before.head.findIndex((it, k) => it === name && left.has(k));
    for (const k of [...left]) {
      // One that is gone stands where it stood.
      if (was < 0 || k >= was) break;
      if (after.head.includes(before.head[k]!)) continue;
      left.delete(k);
      head.push({ name: before.head[k]!, is: "gone" });
      places.push([k, -1]);
    }
    left.delete(was);
    head.push({ name, is: was < 0 ? "new" : "same" });
    places.push([was, n]);
  }
  for (const k of left) {
    head.push({ name: before.head[k]!, is: "gone" });
    places.push([k, -1]);
  }
  const wasCells = (it: Row) => places.map(([was]) => (was < 0 ? "" : it.cells[was] ?? ""));
  const isCells = (it: Row) => places.map(([, is]) => (is < 0 ? "" : it.cells[is] ?? ""));
  const SEP = "\u0001";
  const shared = places.filter(([was, is]) => was >= 0 && is >= 0);
  const key = (it: Row, side: 0 | 1) => shared.map((one) => it.cells[one[side]] ?? "").join(SEP);
  const pairs = aligned(before.rows.map((it) => key(it, 0)), after.rows.map((it) => key(it, 1)));
  if (!pairs) return null;
  const counts = { other: 0, new: 0, gone: 0 };
  const all: Change[] = [];
  const isOtherHead = head.some((it) => it.is !== "same");
  const both = (was: Row, is: Row): Change => {
    const [x, y] = [wasCells(was), isCells(is)];
    if (!isOtherHead && x.every((it, n) => it === y[n])) return { is: "same", n: is.n, cells: y };
    counts.other += 1;
    return { is: "other", n: is.n, cells: y.map((it, n) => (x[n] === it ? it : [x[n]!, it])) };
  };
  let [a, b] = [0, 0];
  for (const [x, y] of [...pairs, [before.rows.length, after.rows.length] as const]) {
    const gone = before.rows.slice(a, x);
    const come = after.rows.slice(b, y);
    // What changed in a row still has most of its values.
    const used = new Set<Row>();
    for (const row of come) {
      const own = isCells(row);
      const twin = gone.slice(0, 200).map((it) => ({ it, like: used.has(it) ? 0 : wasCells(it).filter((one, n) => one === own[n] && one !== "").length + (shared.length && it.cells[shared[0]![0]] === row.cells[shared[0]![1]] ? 0.5 : 0) })).reduce((best, one) => (one.like > best.like ? one : best), { it: null as Row | null, like: 0 });
      if (twin.it && twin.like >= shared.length / 2) {
        for (const it of gone.slice(0, gone.indexOf(twin.it))) {
          if (used.has(it)) continue;
          used.add(it);
          counts.gone += 1;
          all.push({ is: "gone", n: it.n, cells: wasCells(it) });
        }
        used.add(twin.it);
        all.push(both(twin.it, row));
      } else {
        counts.new += 1;
        all.push({ is: "new", n: row.n, cells: isCells(row) });
      }
    }
    for (const it of gone) {
      if (used.has(it)) continue;
      counts.gone += 1;
      all.push({ is: "gone", n: it.n, cells: wasCells(it) });
    }
    if (x < before.rows.length && y < after.rows.length) all.push(both(before.rows[x]!, after.rows[y]!));
    [a, b] = [x + 1, y + 1];
  }
  return { head, counts, rows: folded(all) };
}

/** Only what is near a change. */
function folded(all: Change[]): Change[] {
  const near = new Uint8Array(all.length);
  for (const [n, it] of all.entries()) if (it.is !== "same") near.fill(1, Math.max(0, n - AROUND), n + AROUND + 1);
  const rows: Change[] = [];
  for (let n = 0; n < all.length;) {
    if (near[n]) {
      rows.push(all[n]!);
      n += 1;
      continue;
    }
    let to = n;
    while (to < all.length && !near[to]) to += 1;
    if (to - n === 1) rows.push(all[n]!);
    else rows.push({ is: "gap", count: to - n });
    n = to;
  }
  return rows;
}

/** So many steps are tried to find what both have. */
const STEPS_MOST = 2000;
/** The pairs of equal entries that leave the fewest others, by Myers' way. Nothing when too much is different. */
function aligned(a: string[], b: string[]): [number, number][] | null {
  let from = 0;
  while (from < a.length && from < b.length && a[from] === b[from]) from += 1;
  let end = 0;
  while (end < a.length - from && end < b.length - from && a[a.length - 1 - end] === b[b.length - 1 - end]) end += 1;
  const [n, m] = [a.length - from - end, b.length - from - end];
  const middle: [number, number][] = [];
  if (n && m) {
    const most = Math.min(n + m, STEPS_MOST);
    const far = new Int32Array(2 * most + 3);
    const mid = most + 1;
    const trail: Int32Array[] = [];
    let isFound = false;
    for (let d = 0; d <= most && !isFound; d += 1) {
      trail.push(far.slice(mid - d - 1, mid + d + 2));
      for (let k = -d; k <= d; k += 2) {
        let x = k === -d || (k !== d && far[mid + k - 1]! < far[mid + k + 1]!) ? far[mid + k + 1]! : far[mid + k - 1]! + 1;
        while (x < n && x - k < m && a[from + x] === b[from + x - k]) x += 1;
        far[mid + k] = x;
        if (x >= n && x - k >= m) {
          isFound = true;
          break;
        }
      }
    }
    if (!isFound) return null;
    let [x, y] = [n, m];
    for (let d = trail.length - 1; d >= 0 && (x > 0 || y > 0); d -= 1) {
      const was = (k: number) => trail[d]![k + d + 1] ?? 0;
      const k = x - y;
      const before = k === -d || (k !== d && was(k - 1) < was(k + 1)) ? k + 1 : k - 1;
      const px = d ? was(before) : 0;
      const py = px - before;
      while (x > 0 && y > 0 && (d ? x > px && y > py : true) && a[from + x - 1] === b[from + y - 1]) {
        x -= 1;
        y -= 1;
        middle.push([from + x, from + y]);
      }
      if (d) [x, y] = [px, py];
    }
  }
  return [
    ...Array.from({ length: from }, (_, k): [number, number] => [k, k]), ...middle.reverse(),
    ...Array.from({ length: end }, (_, k): [number, number] => [a.length - end + k, b.length - end + k]),
  ];
}
