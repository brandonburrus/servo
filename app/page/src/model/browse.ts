import type * as Servo from "servo-protocol";

/** A row of a page, at its place in all of them. */
export interface Line {
  at: number;
  row: Servo.BrowserRow;
  text: string;
  /** What is said of it, which a terminal puts in a column by adding spaces. */
  note: string | null;
}

/** Rows that stand together, under a heading when they have one. */
export interface Group {
  head: string | null;
  lines: Line[];
}

export interface Look {
  view: number;
  /** The row that was opened to see the ones within it. */
  within: number | null;
  /** What was typed to find rows, and those that Servo found for it. */
  typed: string;
  found: number[];
  /** The column whose highest value comes first. */
  sorted: number | null;
}

/** What stays the same for a row when its page is shown anew. */
export const keyOf = (rows: Servo.BrowserRow[], at: number) => rows[at]!.id ?? `${at} ${rows[at]!.text}`;

export function lineOf(rows: Servo.BrowserRow[], at: number, usesOther = false): Line {
  const row = rows[at]!;
  const text = (usesOther && row.other) || row.text;
  const parts = /^(\S.*?) {2,}(\S.*)$/su.exec(text);
  return { at, row, text: parts?.[1] ?? text, note: parts?.[2] ?? null };
}

export const hasMore = (rows: Servo.BrowserRow[], at: number) => rows.some((it) => it.within === at);

export function groupsOf(page: Servo.Browser, look: Look): Group[] {
  const { rows } = page;
  const view = page.views[look.view];
  const typed = look.typed.trim().toLowerCase();
  const line = (at: number) => lineOf(rows, at, view?.other);
  const all = rows.map((row, at) => ({ row, at }));
  if (typed) {
    const found = new Set(look.found);
    const lines = all
      .filter(({ row, at }) => row.kind !== "label" && (found.has(at) || `${row.text} ${row.other ?? ""}`.toLowerCase().includes(typed)))
      .map((it) => line(it.at));
    return lines.length ? [{ head: null, lines }] : [];
  }
  const seen = all.filter(({ row }) =>
    look.within === null
      ? row.views.includes(look.view) && (row.within == null || !!view?.within)
      : row.within === look.within);
  const { sorted } = look;
  if (sorted !== null) {
    const value = (it: { row: Servo.BrowserRow }) => it.row.cells?.[sorted]?.value ?? -1;
    const lines = seen.filter(({ row }) => row.kind !== "label" && row.kind !== "whole").sort((a, b) => value(b) - value(a));
    return [{ head: null, lines: lines.map((it) => line(it.at)) }];
  }
  const groups: (Group & { of: number | null })[] = [];
  for (const { row, at } of seen) {
    const last = groups.at(-1);
    if (row.kind === "label") groups.push({ head: row.text, lines: [], of: at });
    else if (row.kind === "head") groups.push({ head: null, lines: [line(at)], of: at });
    else if (last && last.of === (row.under ?? null)) last.lines.push(line(at));
    else groups.push({ head: null, lines: [line(at)], of: row.under ?? null });
  }
  return groups.filter((it) => it.lines.length);
}

/** A diagram as a list: what each box is, and what comes before it. */
export function listOf(diagram: Servo.Diagram): Servo.Browser {
  const nameOf = (end: Servo.DiagramEnd) =>
    "box" in end ? diagram.boxes[end.box]?.name : "group" in end ? diagram.groups?.[end.group]?.title : undefined;
  const rows: Servo.BrowserRow[] = [];
  let group: number | null | undefined = null;
  let head: number | null = null;
  diagram.boxes.forEach((box, at) => {
    if ((box.inside ?? null) !== group) {
      group = box.inside ?? null;
      head = group === null ? null : rows.length;
      if (group !== null)
        rows.push({ kind: "label", text: diagram.groups?.[group]?.title ?? "", mark: { tone: "faint" }, views: [0], sheets: [] });
    }
    const after = (diagram.links ?? []).flatMap((it) => ("box" in it.to && it.to.box === at ? (nameOf(it.from) ?? []) : []));
    const notes = [box.about?.text, after.length ? `After ${after.join(", ")}` : null].filter(Boolean);
    rows.push({
      id: box.id, text: `${box.name}${notes.length ? `  ${notes.join(". ")}` : ""}`, name: box.name, mark: { tone: "faint" },
      cells: [{ text: (box.state ?? []).map((it) => it.text).join(" "), tone: box.state?.at(-1)?.tone ?? "dim" }],
      actions: box.actions ?? [], views: [0], sheets: [], under: head,
    });
  });
  return { rows, views: [{ name: "", columns: [0] }], columns: [{ name: "State" }], actions: diagram.actions ?? [], start: 0, view: 0 };
}
