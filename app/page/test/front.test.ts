import { expect, test } from "vitest";
import { frontOf, withoutFront } from "../src/model/front";

const said = (inner: string) => frontOf(`---\n${inner}\n---\n\n# Title\n`)?.rows?.map(({ name, value }) => [name, value.is === "text" ? value.text : value.is === "list" ? value.items : { source: value.text }]);

test("front matter is read as names and what they say", () => {
  expect(said('type: Technical Spec\ntitle: "Memory: kept"\n# a comment\ntags: [spec, "a, b", \'it\'\'s\']\nempty:\ncount: 3 # of them\nurl: https://a.b/c#d')).toEqual([
    ["type", "Technical Spec"], ["title", "Memory: kept"], ["tags", ["spec", "a, b", "it's"]], ["empty", ""], ["count", "3"], ["url", "https://a.b/c#d"],
  ]);
  expect(said("cast:\n  - Mark\n  - \"[[Link]]\"\nlinks:\n- one\n- two")).toEqual([["cast", ["Mark", "[[Link]]"]], ["links", ["one", "two"]]]);
  expect(said("a: >\n  one\n  two\n\n  three\nb: |\n  x\n    y\nc: long\n  goes on\nd:\n  on the next line")).toEqual([["a", "one two\n\nthree"], ["b", "x\n  y"], ["c", "long goes on"], ["d", "on the next line"]]);
});

test("what has parts of its own stays as it was written", () => {
  expect(said('generated: { by: "x", at: "y" }\nhooks:\n  stop:\n    - run: a\nitems:\n  - name: a\n    b: c')).toEqual([
    ["generated", { source: '{ by: "x", at: "y" }' }], ["hooks", { source: "stop:\n  - run: a" }], ["items", { source: "- name: a\n  b: c" }],
  ]);
  const odd = frontOf("---\ntitle: a\n}{ what\n---\n");
  expect([odd?.rows, odd?.source]).toEqual([null, "title: a\n}{ what"]);
});

test("a rule at the top is no front matter", () => {
  for (const it of ["---\n\nWords\n\n---\n", "---\n\n# Title\n\nNote: this\n\n---\n", "---\n---\n", "---\ntitle: a\n", "# A\n---\na: b\n---\n", " ---\na: b\n---\n", "----\na: b\n----\n"]) expect(frontOf(it), it).toBeNull();
});

test("the text after it stays on its lines and at its letters", () => {
  for (const text of ["---\na: b\n---\n# T\n", "---\r\na: ü😀\r\n---\r\n# T\r\n", "---\na: b\n---", "---\na: b\n...\nx"]) {
    const front = frontOf(text)!;
    const rest = withoutFront(text, front);
    expect(front.lines).toBe(3);
    expect(rest).toHaveLength(text.length);
    expect(rest.split("\n").slice(3)).toEqual(text.split("\n").slice(3));
    expect(rest.split("\n").slice(0, 3).join("").trim()).toBe("");
  }
  expect(withoutFront("# T", null)).toBe("# T");
});

test("long and odd texts do not hang it", () => {
  const at = performance.now();
  for (const it of [`name${" ".repeat(40_000)}x`, `name: a${" ".repeat(40_000)}x`, "a".repeat(20_000), " ".repeat(20_000), '"'.repeat(20_000), "a: [" + "[".repeat(20_000), "a: " + "'".repeat(20_000), "a: [" + ",".repeat(20_000) + "]", "a: [" + "]".repeat(20_000) + "x", "a: x" + " ".repeat(20_000) + "x"]) frontOf(`---\n${it}\n---\n`);
  expect(performance.now() - at).toBeLessThan(500);
});
