import type { Nodes } from "mdast";
import { describe, expect, it } from "vitest";
import { parse, settled } from "../src/model/rich";
import { Growing } from "../src/model/growing";

/** The formulas of a text, with a `*` before those that stand by themselves, and the rest of its words. */
function read(markdown: string) {
  const found: string[] = [];
  let rest = "";
  const see = (it: Nodes) => {
    if (it.type === "formula") found.push(it.value);
    else if (it.type === "formulaBlock") found.push(`*${it.value}`);
    else if ("value" in it) rest += it.value;
    else if ("children" in it) it.children.forEach(see);
  };
  see(parse(markdown));
  return { found, rest };
}

describe("formulas in Markdown", () => {
  it.each([
    ["a $x^2$ b", ["x^2"]],
    ["the $x$-axis and $y$.", ["x", "y"]],
    ["both \\(a+b\\) and \\[c=d\\] here", ["a+b", "c=d"]],
    ["so $$a$$ and $$b$$", ["a", "b"]],
    ["it is $\\text{\\$5}$", ["\\text{\\$5}"]],
    ["**$x$**", ["x"]],
    ["| a |\n|-|\n| $x_1$ |", ["x_1"]],
    ["text:\n$$x = 1$$\nmore", ["*x = 1"]],
    // What would begin a list or a title is part of it.
    ["$$\na\n- b\n= c\n$$\nafter", ["*a\n- b\n= c"]],
    ["\\[\na &= b \\\\\n- c\n\\]", ["*a &= b \\\\\n- c"]],
    ["> $$\n> a\n> - b\n> $$\n> end", ["*a\n- b"]],
    ["- item\n  $$\n  a+b\n  $$\n- two", ["*a+b"]],
  ])("finds those in %j", (markdown, found) => expect(read(markdown).found).toEqual(found));

  it.each([
    "costs $5 or $10 a month", "$5 and then 10$ more", "US$5, A$6", "$HOME and $PATH", "$A/$B", "echo $$", "$ x $",
    "\\$x$", "$$\nx\n\ny\n$$", "$$ unclosed\n- a",
  ])("leaves %j as it is", (markdown) => expect(read(markdown).found).toEqual([]));

  it("leaves what somebody escaped as it is", () => {
    expect(read("\\(optional\\), \\[1\\], and \\[x\\] done")).toEqual({ found: [], rest: "(optional), [1], and [x] done" });
    expect(read("`$x$` and\n\n```sh\necho $$a$$\n```").found).toEqual([]);
  });

  it("reads many that never end as fast as other text", () => {
    for (const sign of ["\\(a ", "\\[a ", "$a ", "$$ a\n", "$$a\n\n", "\\(a \\[a "]) {
      const began = performance.now();
      parse(sign.repeat(5_000));
      expect(performance.now() - began, sign).toBeLessThan(2_000);
    }
  });

  it("reads one that comes bit by bit as one that is there at once", () => {
    const text = "One:\n\n$$\na\n- b\n$$\n\nTwo $x^2$ is \\(y\\).\n\n\\[\nz = 1\n\\]\n\nEnd.";
    const growing = new Growing();
    let last = growing.read("");
    for (let at = 1; at <= text.length; at += 1) last = growing.read(at === text.length ? text : settled(text.slice(0, at)));
    expect(last.children).toEqual(parse(text).children);
  });
});

describe("a formula that is still written", () => {
  it.each([
    ["see $$\nx", "see "], ["a \\(x+", "a "], ["so\n\n\\[\na", "so\n\n"], ["a $x_1 + ", "a "],
  ])("is left out of %j", (text, shown) => expect(settled(text)).toBe(shown));
  it.each(["pay $5", "$HOME", "```sh\necho $$", "`$$` a", "$a$ b", "$$\na\n$$\nb", "it's \\$5", "- \\[ ] one\n- two", `a $$ ${"b ".repeat(300)}`])("is not in %j", (text) => expect(settled(text)).toBe(text));
});
