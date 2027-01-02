import { expect, test } from "vitest";
import { cellsIn, tablesIn, written } from "../src/model/tables";

const TABLE = "| One | Two |\n|---|:-:|\n| a | b \\| c |\n| d |";

test("a table is its titles, the dashes under them, and the rows that follow", () => {
  const text = `Before\n${TABLE}\nAfter`;
  const [it, ...more] = tablesIn(text);
  expect(more).toEqual([]);
  expect(text.slice(it!.from, it!.to)).toBe(TABLE);
  expect(it!.rows).toEqual([["One", "Two"], ["a", "b \\| c"], ["d", ""]]);
});

test("what only looks like one stays text", () => {
  for (const text of ["a | b", "| a | b |", "| a | b |\n| c | d |", `\`\`\`\n${TABLE}\n\`\`\``, `~~~~\n~~~\n${TABLE}`]) expect(tablesIn(text), text).toEqual([]);
  expect(tablesIn(`\`\`\`\n\`\`\`\n${TABLE}`)).toHaveLength(1);
});

test("a cell is its words, without the space around them", () => {
  const words = (line: string) => cellsIn(line).map(({ from, to }) => line.slice(from, to));
  expect(words("|  a b |c|  | d\\| |")).toEqual(["a b", "c", "", "d\\|"]);
});

test("what is written is read as it was", () => {
  const rows = [["Option", "Good"], ["", "yes"], ["Window", ""]];
  const text = written(rows);
  expect(text).toBe("| Option | Good |\n|--------|------|\n|        | yes  |\n| Window |      |");
  expect(tablesIn(text)[0]!.rows).toEqual(rows);
});
