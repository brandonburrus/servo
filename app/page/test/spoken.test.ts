import type { Table } from "mdast";
import type * as Servo from "servo-protocol";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { parse } from "../src/model/rich";
import { Spoken, askedFor, colorOf, commitAt, csvOf, fenceOf, isLong, nextSort, numberIn, orderOf, piecesOf, placeIn, tableSource } from "../src/model/spoken";

describe("names", () => {
  test("a path can say its lines in any of the usual ways", () => {
    const of = placeIn;
    expect(of("src/main.rs")).toEqual({ path: "src/main.rs", lines: null });
    expect(of("src/main.rs:42")).toEqual({ path: "src/main.rs", lines: [42, 42] });
    expect(of("src/main.rs:42:7")).toEqual({ path: "src/main.rs", lines: [42, 42] });
    for (const it of ["a.rs:42-50", "a.rs:42–50", "a.rs#L42-L50", "a.rs#L42-50"]) expect(of(it), it).toEqual({ path: "a.rs", lines: [42, 50] });
    expect(of("a.rs:50-42").lines).toEqual([50, 50]);
    expect(of("a.rs:0").lines).toBeNull();
  });

  test("only what can be a name is asked for", () => {
    for (const it of ["src/main.rs", "Cargo.toml", "main", "feature/sheds", "1c9c4a4", "~/.servo"]) expect(askedFor(it), it).toBe(it);
    expect(askedFor("src/main.rs:42")).toBe("src/main.rs");
    for (const it of ["cargo test", "a", "1.2.3", "42", "foo()", "https://example.com/a.ts", "--all=1", "x".repeat(301)]) expect(askedFor(it), it).toBeNull();
  });

  test("among words, only a path with a folder and a hash with a letter and a digit stand out", () => {
    const of = (text: string) => piecesOf(text).map((it) => (it.name ? `[${it.name}]` : it.text)).join("");
    expect(of("See src/main.rs:42, then ./a/b.ts.")).toBe("See [src/main.rs], then [./a/b.ts].");
    expect(of("Fixed in 1c9c4a4.")).toBe("Fixed in [1c9c4a4].");
    for (const it of ["and/or", "main.rs", "1234567", "defaced", "https://example.com/a/b.ts", "1c9c4a4-draft", "24/7"]) expect(of(it), it).toBe(it);
    expect(piecesOf("a src/b.ts:3 c").map((it) => it.text).join("")).toBe("a src/b.ts:3 c");
  });

  test("an address of a commit at GitHub", () => {
    expect(commitAt("https://github.com/acme/api/commit/1c9c4a4")).toEqual({ repository: "acme/api", sha: "1c9c4a4" });
    expect(commitAt("https://github.com/acme/api/pull/3")).toBeNull();
    expect(commitAt("https://example.com/acme/api/commit/1c9c4a4")).toBeNull();
  });

  test("what CSS takes as a color is one, and a short number is not", () => {
    for (const it of ["#46a3e3", "#46a3e380", "#46A3E3", "rgb(1, 2, 3)", "rgba(70, 163, 227, 0.35)", "hsl(210deg 50% 40%)", "oklch(0.7 0.1 210)"]) expect(colorOf(it), it).toBe(it);
    for (const it of ["#123", "#1234", "#46a3e", "red", "rgb(var(--x))", "url(https://example.com)", "#46a3e3;x"]) expect(colorOf(it), it).toBeNull();
    const gap = " ".repeat(400);
    const began = performance.now();
    expect(colorOf(`rgb(1${gap}1${gap}1${gap}x)`)).toBeNull();
    expect(performance.now() - began).toBeLessThan(50);
  });
});

describe("code", () => {
  test("a fence can say its file", () => {
    const of = (lang: string | null, meta: string | null = null) => fenceOf({ lang, meta });
    expect(of("rust")).toEqual({ language: "rust", file: null });
    expect(of(null)).toEqual({ language: null, file: null });
    expect(of("rust", 'title="src/my file.rs"')).toEqual({ language: "rust", file: "src/my file.rs" });
    expect(of("rust", "src/main.rs")).toEqual({ language: "rust", file: "src/main.rs" });
    expect(of("rust", "{1,3-4}")).toEqual({ language: "rust", file: null });
    expect(of("rust:src/main.rs").file).toBe("src/main.rs");
    expect(of("12:20:src/main.rs").file).toBe("src/main.rs");
    expect(of("src/main.rs")).toMatchObject({ file: "src/main.rs", language: "rs" });
  });

  test("a long block folds, but not for a few lines", () => {
    expect([20, 24, 25].map((it) => isLong(it, false))).toEqual([false, false, true]);
    expect([20, 21].map((it) => isLong(it, true))).toEqual([false, true]);
  });
});

describe("tables", () => {
  test("a title sorts up, down, and not at all", () => {
    const one = nextSort(null, 1);
    const two = nextSort(one, 1);
    expect([one, two, nextSort(two, 1)]).toEqual([{ column: 1, isDown: false }, { column: 1, isDown: true }, null]);
    expect(nextSort(two, 0)).toEqual({ column: 0, isDown: false });
  });

  test("numbers are read with their units", () => {
    expect(["41,200", "$1.50", "−3", "12%", "1.2 s", "96 ms", "2 KiB", "3M", "~5"].map(numberIn)).toEqual([41200, 1.5, -3, 12, 1.2, 0.096, 2048, 3e6, 5]);
    expect(["", "a", "1 apple", "v1.2", "1.2.3"].map(numberIn)).toEqual([null, null, null, null, null]);
  });

  test("rows are sorted as numbers or as words, with the empty ones last", () => {
    expect(orderOf(["1.2 s", "840 ms", "–", "96 ms"], false)).toEqual([3, 1, 0, 2]);
    expect(orderOf(["1.2 s", "840 ms", "–", "96 ms"], true)).toEqual([0, 1, 3, 2]);
    expect(orderOf(["b", "file10", "File2", "a"], false)).toEqual([3, 0, 2, 1]);
    expect(orderOf(["x", "x", "x"], true)).toEqual([0, 1, 2]);
  });

  test("a table is copied as it is sorted", () => {
    const text = "Words.\n\n| A | B |\n|:--|--:|\n| `x` | 1 |\n| a\\|b | 2 |\n";
    const table = parse(text).children.find((it) => it.type === "table") as Table;
    expect(tableSource(table, [1, 0], text)).toBe("| A | B |\n| :--- | ---: |\n| a\\|b | 2 |\n| `x` | 1 |");
    const open = "a | b |\n--|--\nc | d\n";
    const half = parse(open).children[0] as Table;
    expect(tableSource(half, [0], open)).toBe("| a | b |\n| --- | --- |\n| c | d |");
    expect(csvOf([["A", "B"], ['say "hi"', "1,5"]])).toBe('A,B\r\n"say ""hi""","1,5"');
  });
});

describe("what Servo knows", () => {
  const file = (name: string): Servo.Named => ({ name, thing: { is: "file", path: `src/${name}` } });
  const made = (folder: () => string | null = () => "/w") => {
    const asked: string[][] = [];
    const known = new Set(["a.ts"]);
    const ask = async (_: string, { names }: { names: string[] }) => {
      asked.push(names);
      return { root: "/w", found: names.filter((it) => known.has(it)).map(file) };
    };
    return { asked, known, it: new Spoken(() => ({ ask }) as never, folder) };
  };
  beforeEach(() => void vi.useFakeTimers());
  afterEach(() => void vi.useRealTimers());
  const later = () => vi.advanceTimersByTimeAsync(0);

  test("names that are drawn together are asked for together, and once", async () => {
    const { it, asked } = made();
    for (const name of ["a.ts", "b.ts", "a.ts"]) it.ask(name);
    await later();
    expect(asked).toEqual([["a.ts", "b.ts"]]);
    expect(it.of("a.ts")).toEqual(file("a.ts"));
    expect(it.of("b.ts")).toBeNull();
    expect(it.whole("src/a.ts")).toBe("/w/src/a.ts");
    it.ask("a.ts");
    it.ask("b.ts");
    await later();
    expect(asked).toHaveLength(1);
  });

  test("what was nothing is asked for again once files changed, and a branch too", async () => {
    const { it, asked, known } = made();
    for (const name of ["a.ts", "b.ts"]) it.ask(name);
    await later();
    known.add("b.ts");
    it.touch();
    it.touch();
    expect(it.age).toBe(0);
    await vi.advanceTimersByTimeAsync(500);
    expect(it.age).toBe(1);
    for (const name of ["a.ts", "b.ts"]) it.ask(name);
    await later();
    expect(asked).toEqual([["a.ts", "b.ts"], ["b.ts"]]);
    expect(it.of("b.ts")).toEqual(file("b.ts"));
  });

  test("in another folder all is asked for again, and shown until the answer comes", async () => {
    const { it, asked, known } = made();
    it.ask("a.ts");
    await later();
    const was = it.of("a.ts");
    it.forget();
    expect(it.age).toBe(1);
    expect(it.of("a.ts")).toBe(was);
    it.ask("a.ts");
    await later();
    expect(it.of("a.ts"), "the same answer changes nothing").toBe(was);
    known.clear();
    it.forget();
    it.ask("a.ts");
    await later();
    expect(it.of("a.ts")).toBeNull();
    expect(asked).toHaveLength(3);
  });

  test("more than 200 go in parts, and an answer for another folder is dropped", async () => {
    let folder: string | null = "/w";
    const { it, asked } = made(() => folder);
    for (let n = 0; n < 201; n += 1) it.ask(`n${n}`);
    await later();
    expect(asked.map((all) => all.length)).toEqual([200, 1]);
    it.ask("a.ts");
    await Promise.resolve();
    folder = "/other";
    await later();
    expect(it.of("a.ts")).toBeNull();
  });

  test("a chat has no project to ask about", async () => {
    const { it, asked } = made(() => null);
    it.ask("a.ts");
    await later();
    expect(asked).toEqual([]);
  });
});
