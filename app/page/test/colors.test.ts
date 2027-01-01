import { expect, test } from "vitest";
import { colored } from "../src/model/colors";

const FILE = `---
name: example
limits: { cost_usd: 2 }
---
# Compose

Write a haiku.
`;
const seen = (code: string, language: string) => colored(code, language).map((line) => line.map((it) => `${it.color ?? ""}|${it.text}`));

test("the settings at the start of a Markdown file have the colors of settings", () => {
  const lines = seen(FILE, "markdown");
  expect(lines.map((line) => line.map((it) => it.split("|")[1]).join("")).join("\n")).toBe(FILE);
  expect(lines[2]).toEqual(seen("limits: { cost_usd: 2 }", "yaml")[0]);
  expect(lines[2]!.some((it) => it.startsWith("--kk"))).toBe(false);
  expect(lines[4]).toEqual(seen("# Compose", "markdown")[0]);
});

test("a rule further down stays a rule", () => {
  expect(seen("Words\n\n---\n\nname: x\n", "md")[4]).toEqual(["|name: x"]);
  expect(seen("---\nno end", "md").map((it) => it.length)).toEqual([1, 1]);
});
