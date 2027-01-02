/** A table of a typed message, whose text stays Markdown. */
export interface Table {
  from: number;
  to: number;
  rows: string[][];
}

/** The parts of a line of a table, with the places of their words. */
export function cellsIn(line: string): { from: number; to: number }[] {
  const start = line.length - line.trimStart().replace(/^\|/, "").length;
  const end = line.trimEnd().replace(/(?<!\\)\|$/, "").length;
  let from = start;
  return line.slice(start, Math.max(start, end)).split(/(?<!\\)\|/).map((it) => {
    const cell = { from: from + it.length - it.trimStart().length, to: from + it.trimEnd().length };
    from += it.length + 1;
    return cell.to < cell.from ? { from: cell.to, to: cell.to } : cell;
  });
}
const cellsOf = (line: string) => cellsIn(line).map(({ from, to }) => line.slice(from, to));
const ROW = /^ {0,3}\|.*\|\s*$/;
const UNDER_TITLES = /^ {0,3}\|(\s*:?-+:?\s*\|)+\s*$/;

/** The tables in `text`. One has a line of titles, one of dashes, and as many others as follow. */
export function tablesIn(text: string): Table[] {
  if (!text.includes("|")) return [];
  const all: Table[] = [];
  const lines = text.split("\n");
  let at = 0;
  const starts = lines.map((it) => (at += it.length + 1) - it.length - 1);
  let fence = "";
  for (let n = 0; n < lines.length; n += 1) {
    const line = lines[n]!;
    const mark = /^ {0,3}(`{3,}|~{3,})/.exec(line)?.[1];
    if (mark && !fence) fence = mark;
    else if (mark?.startsWith(fence) && line.trim() === mark) fence = "";
    if (fence || !ROW.test(line) || !UNDER_TITLES.test(lines[n + 1] ?? "")) continue;
    const from = starts[n]!;
    const rows = [cellsOf(line)];
    n += 1;
    while (ROW.test(lines[n + 1] ?? "")) rows.push(cellsOf(lines[(n += 1)]!));
    all.push({ from, to: starts[n]! + lines[n]!.length, rows: rows.map((it) => rows[0]!.map((_, c) => it[c] ?? "")) });
  }
  return all;
}

/** `rows` as Markdown, with its columns under one another. */
export function written(rows: string[][]): string {
  const wide = rows[0]!.map((_, c) => Math.max(3, ...rows.map((it) => it[c]!.length)));
  const line = (it: string[]) => `| ${it.map((cell, c) => cell.padEnd(wide[c]!)).join(" | ")} |`;
  return [line(rows[0]!), `|${wide.map((it) => "-".repeat(it + 2)).join("|")}|`, ...rows.slice(1).map(line)].join("\n");
}
