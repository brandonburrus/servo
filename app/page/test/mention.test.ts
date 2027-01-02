import { expect, test } from "vitest";
import type { Branches } from "../src/model/branches";
import type { Attached } from "../src/model/attach";
import { Files, plainPath } from "../src/model/files";
import { type Mention, aroundLabel, mentionOf, piecesOf, placed, saidIn } from "../src/model/mention";
import { namesOf } from "../src/model/names";
import type { Server } from "../src/model/server";
import { apartFrom } from "../src/model/typed";
import { until } from "./world";

const pieces = (text: string) => piecesOf(text, namesOf(text)[0]!).map((it) => (it.isHidden ? `(${it.text})` : it.text));
const said = (it: Mention | undefined) => it && [it.isFolder, it.path, it.tip];

test("a mention shows its name and lines, and keeps the rest of its text", () => {
  expect(pieces("@src/limit.rs:22-26")).toEqual(["(@src/)", "limit.rs", ":22-26"]);
  expect(pieces("@a.rs")).toEqual(["(@)", "a.rs"]);
  expect(pieces('@"my docs/a file.md":3')).toEqual(['(@"my docs/)', "a file.md", '(")', ":3"]);
  expect(pieces("@src/deep/")).toEqual(["(@src/)", "deep", "(/)"]);
  expect(placed("src/limit.rs", [22, 26])).toBe("src/limit.rs, lines 22 to 26");
  expect(placed("src/limit.rs", [22, 22])).toBe("src/limit.rs, line 22");
  expect(placed("src/limit.rs", [22, 22], true)).toBe("src/limit.rs, part of line 22");
});

test("a message that was sent names what went with it", () => {
  const attachment = (name: string, blob: string) => ({ name, blob, media_type: "image/png" });
  const names = saidIn("@a.rs:2 @docs/shot.png @other/shot.png @src/ @review #12 #13", [], {
    files: [{ path: "src/a.rs", lines: 1 }, { path: "#12", lines: 1, kind: "issue" }],
    attachments: [attachment("shot.png", "one"), attachment("shot.png", "two")],
  });
  expect(names.map((it) => said(it.mention))).toEqual([
    [false, "src/a.rs", "src/a.rs, line 2"], [false, null, "docs/shot.png"], [false, null, "other/shot.png"], [true, "src/", "src/"], undefined,
  ]);
  expect(names.map((it) => it.mention?.held?.id)).toEqual([undefined, "one", "two", undefined, undefined]);
  const own: Attached = { tag: "@shot.png", name: "shot.png", path: "/else/shot.png", is: "picture" };
  expect(said(saidIn("see @shot.png.", [own])[0]!.mention)).toEqual(said(mentionOf(own)));
});

test("a name that shows another label keeps its own text", () => {
  expect(aroundLabel('&"Rate limiter"', "Rate limiter")).toEqual(['&"', '"']);
  expect(aroundLabel("#12", "#12")).toEqual(["", ""]);
  expect(aroundLabel("https://github.com/acme/api/pull/12", "#12")).toBeNull();
});

test("words stay apart from a mention, but for the end of a sentence", () => {
  expect(apartFrom("x", true, false)).toEqual([" ", ""]);
  expect(apartFrom(", x", true, false)).toEqual(["", ""]);
  expect(apartFrom("\n", true, true)).toEqual(["", ""]);
  expect(apartFrom("x", false, true)).toEqual(["", " "]);
});

test("opens in the project, elsewhere, or from the message alone", async () => {
  const asked: string[] = [];
  const ask = async (method: string, { path }: { path: string }) => {
    if (method === "files.list") return { entries: [{ name: path ? "a.rs" : "src", kind: path ? "file" : "folder" }] };
    asked.push(`${method} ${path}`);
    const content = { kind: "text", text: "one\ntwo\n", bytes: 8 };
    return method === "files.attach" ? { name: "", path, content } : { ...content, sha256: "1" };
  };
  const server = { ask, call: () => {} } as unknown as Server;
  const it = new Files(() => server, { problem: null, read: async () => ({ root: "/w" }) } as unknown as Branches);
  it.watch();
  it.goTo("/w/src/a.rs", [2, 2], false);
  await until("the file is there", () => it.contentPath === "src/a.rs");
  expect(it.hit).toMatchObject({ path: "src/a.rs", lines: [2, 2] });
  it.goTo("/else/b.rs", null, false);
  await until("the other one is there", () => it.contentPath === "/else/b.rs");
  expect(it.content).toMatchObject({ is: "lines" });
  // It is not read again, and never as a file of the project.
  it.touch();
  await new Promise((done) => setTimeout(done, 20));
  expect(asked).toEqual(["files.read src/a.rs", "files.attach /else/b.rs"]);
  it.hold("pasted.png", "blob", async () => ({ is: "picture", url: "x", isLent: true }));
  await until("the picture is there", () => it.content?.is === "picture");
  expect(it.tabs).toHaveLength(1);
  it.goTo("/w/src", null, true);
  await until("the folder is found", () => it.toRow?.isFolder === true);
  expect(it.content).toMatchObject({ is: "picture" });
  expect(plainPath("/w/a/.././src/")).toBe("/w/src");
});
