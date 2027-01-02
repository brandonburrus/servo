import { describe, expect, it } from "vitest";
import { commandsIn, filesOf, foldersOf, forTerminal, isCalmPage, kindOf, levelIn, libraryRuns, messagesOf, rowsOf, traceOf, wordsIn } from "../src/model/blocks";
import { foldsOf, spread } from "../src/model/folds";
import { markdownOf } from "../src/model/spoken";

const PYTHON = `Traceback (most recent call last):
  File "scripts/seed.py", line 41, in <module>
    main()
  File "/usr/lib/python3.12/site-packages/a.py", line 97, in execute
    raise ex
  File "/usr/lib/python3.12/site-packages/b.py", line 3, in wait
    wait()
a.errors.UniqueViolation: duplicate key`;
const NODE = `TypeError: x is not a function
    at run (/work/src/a.ts:12:5)
    at Module._compile (node:internal/modules/cjs/loader:1105:14)
    at Object.<anonymous> (/work/node_modules/vite/dist/b.js:3:1)`;
const RUST = `thread 'main' panicked at src/main.rs:12:5:
index out of bounds
stack backtrace:
   0: rust_begin_unwind
             at /rustc/9fc6b431/library/std/src/panicking.rs:652:5
   1: core::panicking::panic_fmt
             at /rustc/9fc6b431/library/core/src/panicking.rs:72:14
   2: app::main
             at ./src/main.rs:12:5`;
const GO = `panic: boom

goroutine 1 [running]:
main.run(...)
\t/work/main.go:12 +0x1d
net/http.(*conn).serve(0x1)
\t/usr/local/go/src/net/http/server.go:2009 +0x5f4`;
const TREE = `api/
├── src/
│   ├── main.rs    # where it begins
│   └── store/
│       └── my file.rs
└── Cargo.toml

2 directories, 3 files`;

describe("what a block of code is", () => {
  it.each([
    ["{}", "json", "data"], ["a: 1", "yml", "data"], ["--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b", "diff", "diff"], ["-a\n+b", "diff", null],
    ["ls", "bash", "shell"], ["$ ls", "console", "shell"], [PYTHON, null, "trace"], [PYTHON, "python", null], [NODE, "text", "trace"], [RUST, null, "trace"], [GO, "", "trace"],
    ["1 INFO a\n2 ERROR b", "log", "log"], ["One INFO line", null, null], ["Set it to INFO or\nto ERROR", "text", null], ["web | INFO a\n[x] ERROR b", null, "log"], ["+---+\n| a |\n+---+", null, null], ["a,b\n1,2", "csv", "table"], ["a", "csv", null],
    ["<svg></svg>", "xml", "svg"], ["<a/>", "xml", null], ["<p>", "html", "page"], ["GET /", "http", "http"], [TREE, null, "tree"], [TREE, "bash", "tree"],
    ["fn main() {}", "rust", null], ["plain words", null, null],
  ])("%j as %s is %s", (code, language, kind) => expect(kindOf(code, language)).toBe(kind));
});

describe("JSON and YAML", () => {
  const said = (code: string, language: string) => foldsOf(code, language).map((it) => `${it.from}-${it.to} ${it.depth} ${it.says}`);
  it("fold by brackets, also with brackets in strings", () =>
    expect(said('{\n  "a": [\n    "]",\n    {}\n  ],\n  "b": 1\n}', "json")).toEqual(["0-6 0 2 keys", "1-4 1 2 items"]));
  it("fold by indents, also where the items stand under their name", () =>
    expect(said("a:\n- x: 1\n  y: 2\n- z\nb: |\n  one\n\n  two\nc: 3", "yaml")).toEqual(["0-3 1 2 items", "1-2 2 2 keys", "4-7 1 3 lines"]));
  it("keep a line that ends one part and begins another", () =>
    expect(said('[\n  {\n    "a": 1\n  }, {\n    "b": 2\n  }\n]', "json")).toEqual(["0-6 0 2 items", "1-2 1 1 key", "3-5 1 1 key"]));
  it("shows one long line as many, when nothing in it changes", () => {
    const long = JSON.stringify({ name: "x".repeat(80), list: [1, 2] });
    expect(spread(long, "json").split("\n")).toHaveLength(7);
    const exact = `{"name":"${"x".repeat(80)}","id":12345678901234567890}`;
    expect(spread(exact, "json")).toBe(exact);
  });
});

describe("changes", () => {
  it("have files, counts, and hunks, also when the model counted wrong", () => {
    const files = filesOf("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,9 +1,9 @@ fn a\n one\n-two\n+2\ndiff --git a/y b/y\n--- /dev/null\n+++ b/y\n@@ -0,0 +1 @@\n+new\n+more");
    expect(files.map((it) => [it.path, it.added, it.removed, it.hunks.length])).toEqual([["x", 1, 1, 1], ["y", 2, 0, 1]]);
    expect(files[0]!.hunks[0]!.under).toBe("fn a");
  });
  it("keep a line that looks like the name of a file", () =>
    expect(filesOf("--- a/q.sql\n+++ b/q.sql\n@@ -1,2 +1 @@\n--- old\n same")[0]!.hunks[0]!.lines.map((it) => it.text)).toEqual(["-- old", "same"]));
  it("show all of it or none", () => {
    expect(filesOf("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n--- a/y\n+++ b/y\n@@ ... @@\n+c")).toEqual([]);
    expect(filesOf("commit 1\n\n    Words\n\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b")).toEqual([]);
    const moved = "diff --git a/o.ts b/n.ts\nsimilarity index 100%\nrename from o.ts\nrename to n.ts\ndiff --git a/p.png b/p.png\nindex 1..2 100644\nBinary files a/p.png and b/p.png differ\ndiff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n";
    expect(filesOf(moved).map((it) => [it.path, it.note ?? ""])).toEqual([["n.ts", "Was o.ts"], ["p.png", "Not text"], ["x", ""]]);
  });
  it("name a file that is gone", () => expect(filesOf("--- a/x\n+++ /dev/null\n@@ -1 +0,0 @@\n-a")[0]!.path).toBe("x"));
});

describe("commands", () => {
  it("are copied without their signs and what they printed", () =>
    expect(commandsIn("$ cargo test \\\n    --all\nok\n$ ls\na b")).toBe("cargo test \\\n    --all\nls"));
  it("go on over lines, in a loop, a quote, or a text", () => {
    expect(commandsIn("$ for i in 1 2; do\n>   echo $i\n> done\n1\n2\n$ ls")).toBe("for i in 1 2; do\n  echo $i\ndone\nls");
    expect(commandsIn("$ cat <<EOF > a\nhello\nEOF\n$ ls\na")).toBe("cat <<EOF > a\nhello\nEOF\nls");
    expect(commandsIn("$ git commit -m 'a\n\nb'\n[main 1] a\n$ a |\n  b\nc")).toBe("git commit -m 'a\n\nb'\na |\n  b");
    // What npm prints looks like a command that goes on, and a quote can be a mistake.
    expect(commandsIn("$ npm run build\n\n> app@1 build\n> vite build")).toBe("npm run build");
    expect(commandsIn("$ echo it's\nits\n$ ls")).toBe("echo it's\nls");
  });
  it("go to a terminal without comments, and a script does not", () => {
    expect(forTerminal("# Install it\nnpm i\n\n# and go\nnpm start")).toBe("npm i\nnpm start");
    expect(forTerminal("cat <<E\n# kept\nE")).toBe("cat <<E\n# kept\nE");
    expect(forTerminal("git commit -m 'a\n\n# b\nc'\n# d")).toBe("git commit -m 'a\n\n# b\nc'");
    expect(forTerminal("#!/bin/sh\nls")).toBeNull();
    expect(forTerminal("# nothing")).toBeNull();
  });
});

describe("stack traces", () => {
  const places = (code: string) => traceOf(code).flatMap((it) => it.parts.filter((one) => one.isPlace && !it.isOutside).map((one) => one.text));
  const errors = (code: string) => traceOf(code).filter((it) => it.isError).map((it) => it.parts.map((one) => one.text).join(""));
  const runs = (code: string) => libraryRuns(traceOf(code)).map((it) => it.count);
  it("of Python", () => expect([places(PYTHON), errors(PYTHON), runs(PYTHON)]).toEqual([["scripts/seed.py:41"], ["a.errors.UniqueViolation: duplicate key"], [2]]));
  it("of Node", () => expect([places(NODE), errors(NODE), runs(NODE)]).toEqual([["/work/src/a.ts:12:5"], ["TypeError: x is not a function"], [2]]));
  it("of Rust", () => expect([places(RUST), errors(RUST), runs(RUST)]).toEqual([["src/main.rs:12:5", "./src/main.rs:12:5"], ["thread 'main' panicked at src/main.rs:12:5:"], [2]]));
  it("of Go", () => expect([places(GO), errors(GO)]).toEqual([["/work/main.go:12"], ["panic: boom"]]));
});

it("a log says how bad a line is", () => {
  expect(["12:00 ERROR a", "[warn] b", 'level="error" c', "ts level=info d", "TRACE e", "no information"].map((it) => levelIn(it)?.level ?? null)).toEqual(["error", "warning", "error", "info", "debug", null]);
});

it("values are read as their programs write them", () => {
  expect(rowsOf('a,b\n"x, ""y""","two\nlines"\n1')).toEqual([["a", "b"], ['x, "y"', "two\nlines"], ["1", ""]]);
  expect(rowsOf("a\tb\n1\t2", "tsv")).toEqual([["a", "b"], ["1", "2"]]);
  expect(rowsOf("a;b\n1,5;2")).toEqual([["a", "b"], ["1,5", "2"]]);
  expect(markdownOf([["a", "b"], ["x|y", "two\nlines"]], ["right", null])).toBe("| a | b |\n| ---: | --- |\n| x\\|y | two lines |");
});

it("requests and answers have headers and a body", () => {
  const [asks, answers, last] = messagesOf('POST /a HTTP/1.1\r\nHost: b:80\r\n\r\n{"c":1}\r\n\r\nHTTP/2 204\nX: y\n\nGET /z');
  expect([asks!.asks, asks!.headers, asks!.body, asks!.isData]).toEqual([{ method: "POST", to: "/a", version: "HTTP/1.1" }, [{ name: "Host:", value: " b:80" }], '{"c":1}', true]);
  expect([answers!.answers, last!.asks!.to]).toEqual([{ status: "204", says: "", version: "HTTP/2" }, "/z"]);
});

describe("folders", () => {
  it("have paths, notes, and a top", () => {
    const { top, leaves } = foldersOf(TREE);
    expect(top).toBe("api");
    expect(leaves.map((it) => [it.depth, it.path, it.note, it.isFolder])).toEqual([
      [0, "", "", true], [1, "src", "", true], [2, "src/main.rs", "where it begins", false], [2, "src/store", "", true], [3, "src/store/my file.rs", "", false], [1, "Cargo.toml", "", false],
    ]);
  });
  it("can be written with plain signs, and without a top", () =>
    expect(foldersOf("|-- a/\n|   `-- b.ts\n`-- c.ts").leaves.map((it) => [it.depth, it.path])).toEqual([[0, "a"], [1, "a/b.ts"], [0, "c.ts"]]));
});

it("only a whole page without scripts shows at once", () => {
  expect(["<!doctype html><p>a", "<p>a</p>", "<html><script>a()</script>", '<html><p onclick="a()">'].map(isCalmPage)).toEqual([true, false, false, false]);
});

it("stays fast with any text", () => {
  const most = 59_000;
  const all = [" ", "\n", "a", "a/", "a.", "a.a:", "\\", "$ '\n", "$ cat <<E\n", "│", "[", '{"a":', "\t", "\u2028 ", "| ", "a: \n "].map((it) => it.repeat(most / it.length));
  const begins = ["", "Traceback (most recent call last)\n", "panic: a\n\ta:1\n", "GET /\n\n", "a\n├── a\n├── b", "$ a\n", "diff --git a/a b/a\n"];
  for (const text of [...all, `${",".repeat(6000)}\n${"1,\n".repeat(6000)}`, `Traceback (most recent call last)\n  File "a", line 1\n${"    a\n".repeat(9000)}`])
    for (const begin of begins)
      for (const language of [null, "bash", "json", "yaml", "csv", "diff", "http", "log"]) {
        const value = `${begin}${text}x`;
        const from = performance.now();
        wordsIn({ lang: language, value }, language, " ");
        forTerminal(value);
        if (language === "json" || language === "yaml") foldsOf(value, language);
        expect(performance.now() - from, `${language} ${JSON.stringify(value.slice(0, 80))}`).toBeLessThan(400);
      }
}, 60_000);
