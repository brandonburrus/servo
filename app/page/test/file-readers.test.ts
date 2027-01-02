import { readFileSync } from "node:fs";
import { deflateRawSync, gzipSync } from "node:zlib";
import { describe, expect, test } from "vitest";
import { FILES_MOST, listed, rowsIn } from "../src/model/archive";
import { type Bytes, before, held, opened, sized, whole } from "../src/model/bytes";
import { codeOf, kindOfBytes } from "../src/model/kinds";
import { isMarimo, marimoOf, notebookOf } from "../src/model/notebook";
import { sizeIn, sizeOf } from "../src/model/picture-size";
import { linesFrom, withoutValues } from "../src/model/secrets";
import { changesIn, numbersIn, seen, sheetOf } from "../src/model/values";
import { Database, columnsIn } from "../src/model/sqlite";

const utf = new TextEncoder();
const of = (it: string) => held(utf.encode(it));

/** One file of a tar, with a right sum. */
function tarred(name: string, body: Uint8Array | string = "", { kind = "0", size }: { kind?: string; size?: number } = {}) {
  const bytes = typeof body === "string" ? utf.encode(body) : body;
  const head = Buffer.alloc(512);
  head.write(name.slice(0, 100), 0);
  head.write("0000644\0", 100);
  head.write(`${(size ?? bytes.length).toString(8).padStart(11, "0")}\0`, 124);
  head.write("        ", 148);
  head.write(kind, 156);
  head.write("ustar\x0000", 257);
  head.write(`${head.reduce((a, b) => a + b, 0).toString(8).padStart(6, "0")}\0 `, 148);
  return Buffer.concat([head, bytes, Buffer.alloc((512 - (bytes.length % 512)) % 512)]);
}
const tar = (...parts: Buffer[]) => Buffer.concat([...parts, Buffer.alloc(1024)]);

function zipped(files: { name: string; body?: Uint8Array; claims?: number }[]) {
  const parts: Buffer[] = [];
  const index: Buffer[] = [];
  let at = 0;
  for (const { name, body = new Uint8Array(), claims = body.length } of files) {
    const own = Buffer.from(name);
    const packed = deflateRawSync(body);
    const head = Buffer.alloc(30);
    head.writeUInt32LE(0x04034b50, 0);
    head.writeUInt16LE(8, 8);
    head.writeUInt32LE(packed.length, 18);
    head.writeUInt32LE(claims, 22);
    head.writeUInt16LE(own.length, 26);
    const line = Buffer.alloc(46);
    line.writeUInt32LE(0x02014b50, 0);
    line.writeUInt32LE(packed.length, 20);
    line.writeUInt32LE(claims, 24);
    line.writeUInt16LE(own.length, 28);
    line.writeUInt32LE(at, 42);
    parts.push(head, own, packed);
    index.push(line, own);
    at += 30 + own.length + packed.length;
  }
  const list = Buffer.concat(index);
  const end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0);
  end.writeUInt16LE(Math.min(files.length, 0xffff), 8);
  end.writeUInt16LE(Math.min(files.length, 0xffff), 10);
  end.writeUInt32LE(list.length, 12);
  end.writeUInt32LE(at, 16);
  return Buffer.concat([...parts, list, end]);
}

describe("bytes of a file", () => {
  test("come in parts, all of the same file", async () => {
    const all = Uint8Array.from({ length: 5_000_000 }, (_, n) => n % 251);
    const asked: unknown[] = [];
    const ask = async (_: string, it: { offset: number; limit?: number | null; version?: string | null }) => {
      asked.push([it.offset, it.limit, it.version]);
      return { data_b64: Buffer.from(all.subarray(it.offset, it.offset + Math.min(it.limit!, 2_000_000))).toString("base64"), bytes: all.length, version: "v1" };
    };
    const it = await opened({ ask } as never, "/p", "a.pdf");
    expect([it.size, await it.read(2, 5), asked.length]).toEqual([5_000_000, all.slice(2, 5), 1]);
    const heard: number[] = [];
    expect(Buffer.compare((await whole(it, undefined, (part) => heard.push(part)))!, all)).toBe(0);
    expect(asked.slice(1).every((one) => (one as unknown[])[2] === "v1")).toBe(true);
    expect(heard.at(-1)).toBe(1);
    expect(await it.read(4_999_999, 9_000_000)).toHaveLength(1);
  });
  test("of an earlier state come after each other", async () => {
    const all = utf.encode("one and two");
    const it = await before(async (at) => ({ data_b64: Buffer.from(all.subarray(at, at + 4)).toString("base64"), bytes: all.length, next: at + 4 < all.length ? at + 4 : null }));
    expect(await it.read(0, 99)).toEqual(all);
  });
  test("are said as people do", () => {
    expect([1, 999, 1500, 57_344, 2_100_000, 48_200_000, 999_999, 3e12].map(sized)).toEqual(["1 byte", "999 bytes", "2 KB", "57 KB", "2.1 MB", "48 MB", "1.0 MB", "3.0 TB"]);
  });
});

test("the first bytes say what a file is, and then its name", () => {
  const kind = (path: string, head: string) => kindOfBytes(path, Uint8Array.from(head, (it) => it.charCodeAt(0)));
  expect(kind("a", "%PDF-1.7")).toBe("pdf");
  expect(kind("a.pdf", "nothing")).toBe("other");
  expect(kind("a.db", "SQLite format 3\0")).toBe("database");
  expect(kind("a.db", "Berkeley")).toBe("other");
  expect(kind("a.docx", "PK\x03\x04")).toBe("archive");
  expect(kind("a.mp3", "ID3")).toBe("audio");
  expect(kind("a.woff2", "wOF2")).toBe("font");
  expect(kind("a.exe", "MZ")).toBe("other");
  expect(["a/.env.local", ".npmrc", "x.pem", "a.jsonl", "b.patch", "c.ts", ".aws/credentials"].map(codeOf)).toEqual(["dotenv", "npmrc", "pem", "jsonl", "diff", "ts", "credentials"]);
});

describe("archives", () => {
  test("a zip lists what is in it, with folders first", async () => {
    const it = await listed(held(zipped([{ name: "b/", }, { name: "b/two.txt", body: utf.encode("22") }, { name: "b/one.txt" }, { name: "a.txt" }, { name: "c/d/e.zip" }])));
    expect([it.format, it.isCut]).toEqual(["ZIP", false]);
    expect(rowsIn(it.files).map((row) => (row.is === "folder" ? `${row.path}/` : `${row.isInside ? "  " : ""}${row.name} ${row.bytes}`))).toEqual(["b/", "  one.txt 0", "  two.txt 2", "c/d/", "  e.zip 0", "a.txt 0"]);
  });
  test("a zip that says it holds petabytes takes no more room than its list", async () => {
    const file = zipped(Array.from({ length: 30_000 }, (_, n) => ({ name: `${n}.txt`, claims: 0xfffffffe })));
    const read: number[] = [];
    const own: Bytes = { size: file.length, read: (from, to) => (read.push(Math.min(to, file.length) - from), Promise.resolve(new Uint8Array(file.subarray(from, to)))) };
    const it = await listed(own);
    expect([it.files.length, it.isCut, it.files[0]!.bytes]).toEqual([FILES_MOST, true, 0xfffffffe]);
    // None of what is packed was read.
    expect(read.reduce((a, b) => a + b, 0)).toBeLessThan(2_000_000);
  });
  test("a damaged zip says so", async () => {
    await expect(listed(held(utf.encode(`PK\x03\x04${"x".repeat(300)}`)))).rejects.toThrow("damaged");
    const file = zipped([{ name: "a" }]);
    file.writeUInt32LE(0x7fffffff, file.length - 10);
    await expect(listed(held(file))).rejects.toThrow("damaged");
  });
  test("a tar lists its files, also with long names, links and large sizes", async () => {
    const long = `${"deep/".repeat(40)}end.txt`;
    const pax = (() => { const body = ` path=${long}x\n`; let n = body.length + 3; n = body.length + String(n).length; return `${n}${body}`; })();
    const file = tar(tarred("dir/", "", { kind: "5" }), tarred("dir/a.txt", "hello"), tarred("././@LongLink", `${long}\0`, { kind: "L" }), tarred("cut", "1"), tarred("PaxHeaders/x", pax, { kind: "x" }), tarred("cut2", "22"), tarred("link", "", { kind: "2", size: 9999 }), tarred("./last", "333"));
    for (const [bytes, format] of [[file, "TAR"], [gzipSync(file), "TAR, gzip"]] as const) {
      const it = await listed(held(bytes));
      expect([it.format, it.isCut]).toEqual([format, false]);
      expect(it.files).toEqual([{ path: "dir/a.txt", bytes: 5 }, { path: long, bytes: 1 }, { path: `${long}x`, bytes: 2 }, { path: "last", bytes: 3 }]);
    }
  });
  test("a gzip of one file says its name", async () => {
    const it = gzipSync("only words");
    it[3] = 8;
    const named = Buffer.concat([it.subarray(0, 10), Buffer.from("notes.txt\0"), it.subarray(10)]);
    expect((await listed(held(named))).files).toEqual([{ path: "notes.txt", bytes: null }]);
  });
  test("a zip bomb ends at the limits and takes little memory", async () => {
    // 1.2 GB of zeros in one file, in about 1 MB.
    const piece = Buffer.alloc(64 * 1024 * 1024);
    const { createGzip } = await import("node:zlib");
    const zip = createGzip();
    const parts: Buffer[] = [];
    zip.on("data", (it: Buffer) => parts.push(it));
    zip.write(tarred("first.txt", "1"));
    zip.write(tarred("bomb", "", { size: 1216 * 1024 * 1024 }));
    for (let n = 0; n < 19; n += 1) zip.write(piece);
    zip.write(tarred("never seen", "1"));
    await new Promise((done) => zip.end(() => done(null)));
    const from = process.memoryUsage().arrayBuffers;
    let most = 0;
    const file = Buffer.concat(parts);
    expect(file.length).toBeLessThan(3_000_000);
    const eye = setInterval(() => (most = Math.max(most, process.memoryUsage().arrayBuffers)), 10);
    const it = await listed(held(file));
    clearInterval(eye);
    expect(it.isCut).toBe(true);
    expect(it.files.map((one) => one.path)).toEqual(["first.txt", "bomb"]);
    expect(most - from).toBeLessThan(200_000_000);
  }, 30_000);
  test("a tar with more files than anybody looks through is cut", async () => {
    const one = tarred("f", "");
    const it = await listed(held(gzipSync(Buffer.concat(Array.from({ length: FILES_MOST + 500 }, () => one)))));
    expect([it.isCut, it.files.length >= FILES_MOST, it.files.length < FILES_MOST + 500]).toEqual([true, true, true]);
  });
  test("a tar.gz that ends too early shows what came before", async () => {
    const noise = Uint8Array.from({ length: 200_000 }, (_, n) => (n * 7919) % 256 ^ (n >> 7));
    const file = gzipSync(tar(tarred("a", "1"), tarred("b", noise), tarred("c", "1")));
    expect((await listed(held(file.subarray(0, file.length - 400)))).files.map((it) => it.path)).toContain("a");
  });
});

describe("databases", () => {
  const file = held(new Uint8Array(readFileSync(new URL("files/shop.db", import.meta.url))));
  test("its tables and their rows are read", async () => {
    const it = await Database.open(file);
    const tables = await it.tables();
    expect(tables.map((one) => [one.name, one.columns.map((column) => column.name)])).toEqual([["orders", ["id", "customer", "total", "note", "data"]], ["plans", ["each", "name"]], ["pairs", ["a", "b", "late"]]]);
    const orders = await it.rows(tables[0]!);
    expect([orders.rows.length, orders.hasMore]).toEqual([1000, true]);
    expect(orders.rows[0]).toEqual(["1", "Customer 1", "1.25", null, "x'01ff'"]);
    // A value that is longer than a page.
    expect(orders.rows[3]![3]).toBe(`${"x".repeat(2000)}…`);
    expect(orders.rows[999]![1]).toBe("Customer 1000");
    expect((await it.rows(tables[0]!, 2000)).rows.map((row) => Number(row[0]))).toEqual(Array.from({ length: 1500 }, (_, n) => n + 1));
    expect(await it.rows(tables[1]!)).toEqual({ rows: [["20", "Free"], ["100", "Team"], ["600", "Business"]], hasMore: false });
    expect((await it.rows(tables[2]!)).rows).toEqual([["9223372036854775807", "ü", "none yet"], ["-5", null, "none yet"], ["70000", "z", "now"]]);
  });
  test("damage ends in an error and never in a loop", async () => {
    const all = new Uint8Array(await file.read(0, file.size));
    let seed = 1;
    const next = () => (seed = (seed * 48271) % 2147483647);
    let failed = 0;
    for (let n = 0; n < 150; n += 1) {
      const own = all.slice();
      for (let k = 0; k < 30; k += 1) own[100 + (next() % (k % 2 ? 4000 : own.length - 100))] = next() % 256;
      try {
        const it = await Database.open(held(own));
        for (const table of await it.tables()) await it.rows(table);
      } catch (error) {
        expect((error as Error).message).toMatch(/damaged/);
        failed += 1;
      }
    }
    expect(failed).toBeGreaterThan(10);
    await expect(Database.open(of("SQLite format 3\0"))).rejects.toThrow("damaged");
  });
  test("a page that leads to itself is followed once", async () => {
    const all = new Uint8Array(await file.read(0, file.size));
    const tables = await (await Database.open(file)).tables();
    const at = (tables[0]!.root - 1) * 1024;
    expect(all[at]).toBe(5);
    new DataView(all.buffer).setUint32(at + 8, tables[0]!.root);
    const it = await Database.open(held(all));
    await expect(it.rows(tables[0]!, 5000)).rejects.toThrow("damaged");
  });
  test("the words that make a table name its columns", () => {
    const names = (sql: string) => columnsIn(sql).columns.map((it) => `${it.name}${it.isRow ? "*" : ""}`);
    expect(names("CREATE TABLE t(a INTEGER PRIMARY KEY, [b c] TEXT DEFAULT 'x, y', \"d\"\"e\" NUMERIC(10, 2), g AS (a + 1), h INT AS (a) STORED, UNIQUE(a, h))")).toEqual(["a*", "b c", 'd"e', "h"]);
    expect(names("CREATE TABLE t(a INT PRIMARY KEY, b INTEGER)")).toEqual(["a", "b"]);
    expect(names("CREATE TABLE t(a INTEGER, b TEXT, PRIMARY KEY(a))")).toEqual(["a*", "b"]);
  });
});

describe("tables of values", () => {
  test("quotes, lines in values, and other signs between them", () => {
    const it = sheetOf('\ufeffname,says\r\n"Smith, J","a ""b""\nc"\r\nplain,\r\n\r\nlast,one');
    expect(it.head).toEqual(["name", "says"]);
    expect(it.rows).toEqual([{ n: 2, cells: ["Smith, J", 'a "b"\nc'] }, { n: 4, cells: ["plain", ""] }, { n: 6, cells: ["last", "one"] }]);
    expect(sheetOf("a;b\n1,5;2").by).toBe(";");
    expect(sheetOf("a\tb\n1\t2", true).rows[0]!.cells).toEqual(["1", "2"]);
    expect(sheetOf('a,b\n"never ends,2\n3').rows).toHaveLength(1);
    expect(sheetOf("a,,c\n1,2,3,4").head).toEqual(["a", "Column 2", "c", "Column 4"]);
  });
  test("five megabytes take a moment", () => {
    const text = `a,b,c\n${'12,"some, words",3.5\n'.repeat(190_000)}`;
    const from = performance.now();
    expect(sheetOf(text).rows).toHaveLength(190_000);
    expect(performance.now() - from).toBeLessThan(2000);
  });
  test("sorts numbers as numbers, and leaves empty ones last", () => {
    const { head, rows } = sheetOf("k,n\na,10\nb,9\nc,\nd,-1");
    expect(numbersIn(head, rows)).toEqual([false, true]);
    const keys = (isDown: boolean) => seen(rows, "", { at: 1, isDown }, true).map((it) => it.cells[0]).join("");
    expect([keys(false), keys(true)]).toEqual(["dbac", "abdc"]);
    expect(seen(rows, "B", null, false)).toHaveLength(1);
  });
  test("what changed is told by value", () => {
    const rows = Array.from({ length: 40 }, (_, n) => `k${n},x${n},${n}`);
    const was = sheetOf(["key,name,n", ...rows].join("\n"));
    const now = [...rows];
    now[10] = "k10,other,10";
    now.splice(20, 1);
    now.push("k40,x40,40");
    const it = changesIn(was, sheetOf(["key,name,n", ...now].join("\n")))!;
    expect(it.counts).toEqual({ other: 1, new: 1, gone: 1 });
    expect(it.rows.filter((row) => row.is !== "same")).toEqual([
      { is: "gap", count: 8 }, { is: "other", n: 12, cells: ["k10", ["x10", "other"], "10"] }, { is: "gap", count: 5 },
      { is: "gone", n: 22, cells: ["k20", "x20", "20"] }, { is: "gap", count: 15 }, { is: "new", n: 41, cells: ["k40", "x40", "40"] },
    ]);
  });
  test("a column that came or went is one change, not every row", () => {
    const it = changesIn(sheetOf("a,b,c\n1,2,3\n4,5,6"), sheetOf("a,c,d\n1,3,x\n4,6,y"))!;
    expect(it.head).toEqual([{ name: "a", is: "same" }, { name: "b", is: "gone" }, { name: "c", is: "same" }, { name: "d", is: "new" }]);
    expect(it.rows).toHaveLength(2);
  });
});

describe("notebooks", () => {
  test("cells with what they said last", () => {
    const it = notebookOf(JSON.stringify({
      metadata: { language_info: { name: "python", version: "3.13.1" } },
      cells: [
        { cell_type: "markdown", source: ["# Title\n", "words"], attachments: { "a.png": { "image/png": "AAAA" } } },
        { cell_type: "code", execution_count: 3, source: "1+1", outputs: [
          { output_type: "stream", name: "stdout", text: ["10%\r", "20%\n"] }, { output_type: "stream", name: "stdout", text: "done" },
          { output_type: "error", ename: "E", traceback: ["\u001b[0;31mE\u001b[0m: no"] },
          { output_type: "execute_result", data: { "text/plain": "x", "text/html": "<div>\n<style>\n a {}\n\n b {}\n</style>\n<script>alert(1)</script><table>\n\n    <tr><td>1</td></tr></table></div>" } },
          { output_type: "display_data", data: { "image/png": "AA\nAA" } }, { output_type: "display_data", data: { "application/vnd.plotly.v1+json": {} } },
        ] },
      ],
    }))!;
    expect(it.speaks).toBe("Python 3.13");
    expect(it.cells[0]).toEqual({ is: "words", text: "# Title\nwords", pictures: new Map([["a.png", "image/png;AAAA"]]) });
    expect(it.cells[1]).toEqual({ is: "code", code: "1+1", n: 3, out: [
      { is: "text", text: "20%\ndone", isError: false }, { is: "text", text: "E: no", isError: true },
      { is: "words", text: "<div>\n<table>\n<tr><td>1</td></tr></table></div>" }, { is: "picture", data: "AAAA", type: "image/png" }, { is: "left out", what: "application/vnd.plotly.v1+json" },
    ] });
    expect([notebookOf("{}"), notebookOf("[1]"), notebookOf("no"), notebookOf('{"cells":[null,1,{"cell_type":"code","outputs":[3]}]}')?.cells.length]).toEqual([null, null, null, 3]);
  });
  test("marimo writes them as Python", () => {
    const text = `import marimo

__generated_with = "0.9.0"
app = marimo.App(width="medium")


@app.cell
def _(mo):
    mo.md(r"""
    # Hello

    words
    """)
    return


@app.cell(hide_code=True)
def _(
    a,
    b,
):
    c = a + b
    c
    return (c,)


@app.function
def twice(x):
    return x * 2


if __name__ == "__main__":
    app.run()
`;
    expect([isMarimo("a.py", text), isMarimo("a.py", "import marimo"), isMarimo("a.md", text)]).toEqual([true, false, false]);
    expect(marimoOf(text).cells).toEqual([
      { is: "words", text: "# Hello\n\nwords", pictures: new Map() },
      { is: "code", code: "c = a + b\nc", n: null, out: [] },
      { is: "code", code: "def twice(x):\n    return x * 2", n: null, out: [] },
    ]);
  });
});

describe("the size that a picture says", () => {
  const of = (...parts: (string | number[])[]) => new Uint8Array([...parts.flatMap((it) => (typeof it === "string" ? [...Buffer.from(it, "latin1")] : it)), ...new Uint8Array(40)]);
  test("is read from each format", () => {
    expect(sizeIn(readFileSync(new URL("../src/host/samples/dashboard.png", import.meta.url)))).toEqual({ width: 1280, height: 800 });
    const size = { width: 300, height: 2 };
    expect(sizeIn(of("GIF89a", [0x2c, 1, 2, 0]))).toEqual(size);
    expect(sizeIn(of("RIFF", [0, 0, 0, 0], "WEBPVP8X", [10, 0, 0, 0, 0, 0, 0, 0, 0x2b, 1, 0, 1, 0, 0]))).toEqual(size);
    expect(sizeIn(of([0xff, 0xd8, 0xff, 0xe0, 0, 4, 9, 9, 0xff, 0xc0, 0, 17, 8, 0, 2, 1, 0x2c]))).toEqual(size);
    expect(sizeIn(of([0, 0, 0, 32], "ftypavif", [0, 0, 0, 20], "ispe", [0, 0, 0, 0, 0, 0, 1, 0x2c, 0, 0, 0, 2]))).toEqual(size);
  });
  test("is nothing in a file that is no picture, or ends too soon", () => {
    expect(sizeIn(of("hello"))).toBeNull();
    expect(sizeIn(new Uint8Array([0x89, 0x50, 0x4e, 0x47]))).toBeNull();
    expect(sizeIn(of([0xff, 0xd8, 0xff, 0xe0, 0, 0, 0, 0]))).toBeNull();
  });
});

test("a change of a file with keys can show without their values, line by line", () => {
  const lines = [{ side: "both", text: "# Keys" }, { side: "before", text: "API_KEY=sk_test_one" }, { side: "after", text: "API_KEY=sk_test_two" }] as const;
  const [hunk] = withoutValues([{ before: 1, after: 1, lines: [...lines] }], "dotenv");
  expect(hunk!.lines.map((it) => it.side)).toEqual(["both", "before", "after"]);
  expect(JSON.stringify(hunk)).not.toContain("sk_test");
  expect(hunk!.lines[1]!.text).toMatch(/^API_KEY=/);
});

describe("a file that is made to keep the app busy", () => {
  const withSize = (size: string) => {
    const head = tarred("a", "x");
    head.write(size.padEnd(12, "\0"), 124);
    head.write("        ", 148);
    head.write(`${head.subarray(0, 512).reduce((a, b) => a + b, 0).toString(8).padStart(6, "0")}\0 `, 148);
    return tar(head);
  };
  test("is a tar that leads back to its beginning", async () => {
    const bad = withSize("-0001000");
    await expect(listed(held(bad), () => false)).rejects.toThrow("damaged");
    await expect(listed(held(gzipSync(bad)), () => false)).rejects.toThrow("damaged");
  });
  test("is a database with many rows in one place", async () => {
    const page = Buffer.alloc(65_536);
    page.write("SQLite format 3\0", 0, "latin1");
    page.writeUInt16BE(1, 16);
    const count = 16_000;
    page[100] = 13;
    page.writeUInt16BE(count, 103);
    for (let n = 0; n < count; n += 1) page.writeUInt16BE(33_000, 108 + n * 2);
    // One record of 30,000 bytes, which has nothing but empty values.
    page.set([0x81, 0xea, 0x30, 1, 0x81, 0xea, 0x2f], 33_000);
    const began = performance.now();
    const beats: number[] = [];
    const timer = setInterval(() => beats.push(performance.now()), 20);
    await (await Database.open(held(page))).tables();
    clearInterval(timer);
    expect(performance.now() - began).toBeLessThan(5000);
    // The page can draw and hear meanwhile.
    if (performance.now() - began > 300) expect(beats.length).toBeGreaterThan(5);
    const left = performance.now();
    await (await Database.open(held(page))).tables(() => true);
    expect(performance.now() - left).toBeLessThan(200);
  });
  test("is a notebook with signs that never end, or with a lot of output", () => {
    const out = (text: string) => ({ output_type: "stream", name: "stdout", text });
    const began = performance.now();
    const it = notebookOf(JSON.stringify({ cells: [
      { cell_type: "code", source: "", outputs: [out("\u001b]".repeat(1_000_000))] },
      { cell_type: "code", source: "", outputs: Array.from({ length: 5000 }, () => out("y".repeat(1000))) },
      { cell_type: "code", source: "", outputs: Array.from({ length: 5000 }, () => ({ output_type: "error", ename: "a", evalue: "b" })).flatMap((one) => [one, out("z")]) },
      { cell_type: "code", source: "", outputs: [{ output_type: "display_data", data: { "text/html": `<table>${"<style ".repeat(10_000)}${" ".repeat(20_000)}` } }] },
    ] }))!;
    marimoOf(`import marimo\napp = marimo.App()\n@app.cell\ndef _():\n${"    return (\n".repeat(200_000)}`);
    marimoOf(`import marimo\napp = marimo.App()\n@app.cell\ndef _():\n    mo.md("""${'""",'.repeat(200_000)}`);
    expect(performance.now() - began).toBeLessThan(2500);
    const [, long, many] = it.cells.map((one) => (one.is === "code" ? one.out : []));
    expect(long).toHaveLength(1);
    expect(long![0]!.is === "text" && long![0]!.text.length).toBeLessThan(101_000);
    expect(many!.length).toBeLessThanOrEqual(201);
  });
});

test("the size of a picture is found behind anything that a camera writes before it", async () => {
  const jpeg = Buffer.concat([Buffer.from([0xff, 0xd8]), ...Array.from({ length: 5 }, () => Buffer.concat([Buffer.from([0xff, 0xe1, 0xff, 0xff]), Buffer.alloc(65_533)])), Buffer.from([0xff, 0xc0, 0, 17, 8, 0xff, 0xff, 0xff, 0xff]), Buffer.alloc(40)]);
  expect(sizeIn(jpeg.subarray(0, 256 * 1024))).toBeNull();
  expect(await sizeOf(held(jpeg))).toEqual({ width: 65_535, height: 65_535 });
  const tiff = Buffer.alloc(80);
  tiff.write("II*\0", 0, "latin1");
  tiff.writeUInt32LE(8, 4);
  tiff.writeUInt16LE(2, 8);
  for (const [n, tag, size] of [[0, 256, 90_000], [1, 257, 80_000]] as const) {
    tiff.writeUInt16LE(tag, 10 + n * 12);
    tiff.writeUInt16LE(4, 12 + n * 12);
    tiff.writeUInt32LE(size, 18 + n * 12);
  }
  expect(await sizeOf(held(tiff))).toEqual({ width: 90_000, height: 80_000 });
  const png = readFileSync(new URL("../src/host/samples/dashboard.png", import.meta.url));
  const icon = Buffer.alloc(22);
  icon.writeUInt16LE(1, 2);
  icon.writeUInt16LE(1, 4);
  icon.writeUInt32LE(22, 18);
  expect(await sizeOf(held(Buffer.concat([icon, png])))).toEqual({ width: 1280, height: 800 });
  expect(await sizeOf(of("nothing that has a size, and long enough"))).toBeNull();
});

test("a changed password on a line of its own is hidden on both sides", () => {
  const line = (side: "both" | "before" | "after", text: string) => ({ side, text });
  const whole = { before: 1, after: 1, lines: [line("both", "machine x login me password"), line("before", "oldpass"), line("after", "NEWPASS"), line("both", "machine y login me")] };
  const [hidden] = withoutValues([whole], "netrc");
  expect(hidden!.lines.map((it) => it.text)).toEqual(["machine x login me password", "••••••••••", "••••••••••", "machine y login me"]);
  // The word can be just outside of what is near a change.
  const near = { before: 2, after: 2, lines: whole.lines.slice(1) };
  expect(JSON.stringify(linesFrom(hidden!, [near]))).not.toMatch(/oldpass|NEWPASS/);
  const alone = { before: 9, after: 9, lines: [line("both", "secret1"), line("before", "machine a"), line("after", "machine b")] };
  expect(JSON.stringify(withoutValues([alone], "netrc"))).not.toContain("secret1");
});
