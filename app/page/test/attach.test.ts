import type * as Servo from "servo-protocol";
import { describe, expect, it } from "vitest";
import { Attachments } from "../src/model/attach";
import { moved, namesOf, tagOf } from "../src/model/names";
import type { Server } from "../src/model/server";
import { iconOf } from "../src/model/file-icon";
import { fileURLToPath } from "node:url";
import { existsSync } from "node:fs";

const PNG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 1]);
const png = (last: number) => Uint8Array.from([...PNG.slice(0, 8), last]);

const FILES: Record<string, Partial<Servo.FileToAttach> & { content: Servo.FileContent }> = {
  "src/a.rs": { content: { kind: "text", bytes: 14, text: "one\ntwo\nthree\n" } },
  "shot.png": { content: { kind: "picture", bytes: 9, media_type: "image/png", data_b64: "iVBORw0KGgoB" } },
  "/else/shot.png": { content: { kind: "picture", bytes: 9, media_type: "image/png", data_b64: "iVBORw0KGgoC" } },
};

/** What a draft has attached, with a Servo that knows `FILES`. */
function draft() {
  const asked: string[] = [];
  const server = {
    async ask(_: string, { path }: { path: string }) {
      asked.push(path);
      const file = FILES[path];
      if (!file) throw new Error(`there is no ${path}`);
      return { name: path.split("/").at(-1)!, path, ...file };
    },
  } as unknown as Server;
  const own = new Attachments(() => server, () => "/work", () => {});
  let text = "";
  return {
    own, asked,
    get text() {
      return text;
    },
    type(now: string, how: "typed" | "pasted" | "back" | "undone" = "typed") {
      own.edited(text, now, how);
      text = now;
    },
    add(...given: Parameters<Attachments["add"]>[0]) {
      return own.add(given, () => text, (names) => this.type(text + names));
    },
  };
}
const tags = (own: Attachments, text: string) => own.of(text).map((it) => it.tag);

describe("names in a message", () => {
  const said = (text: string) => namesOf(text).map((it) => `${it.sign}${it.path}${it.lines ? ` ${it.lines.join("-")}` : ""}`);

  it("are the words after a sign, without the sentence around them", () => {
    expect(said('see @src/a.rs, (@b) and @"my file.md":3-5. #12!')).toEqual(["@src/a.rs", "@my file.md 3-5", "#12"]);
    expect(said("@a.rs:22 @a.rs:9-3 me@here.com #12a")).toEqual(["@a.rs 22-22", "@a.rs"]);
    expect(said("/run @a.rs")).toEqual(["@a.rs"]);
    expect(said("!cat @a.rs")).toEqual([]);
  });
  it("are sessions after an &, by a title in quotes or an ID", () => {
    expect(said('ask &"Rate limiter", &01K3TA. and &"a b":3')).toEqual(["&Rate limiter", "&01K3TA", "&a b"]);
    expect(said('a && b, R&D, a & b, &name, &012, &01K3TA_x, &"", &" ", &"a\nb"')).toEqual([]);
  });
  it("are written so that they are read as they were", () => {
    for (const path of ["src/a.rs", "my file.md", "odd.", "a:12"]) expect(namesOf(`x ${tagOf(path)} y`)[0]!.path).toBe(path);
    expect(tagOf("a.rs", [3, 5])).toBe("@a.rs:3-5");
    expect(tagOf("a b.rs", [3, 3])).toBe('@"a b.rs":3');
  });
  it("stay marked where they go when the text around them changes", () => {
    const marks = moved([], "ab", "a@x b", "pasted");
    expect(marks).toEqual([{ from: 1, to: 4, is: "pasted" }]);
    expect(moved(marks, "a@x b", "so a@x b", "typed")).toEqual([{ from: 4, to: 7, is: "pasted" }]);
    expect(moved(marks, "a@x b", "ab", "typed")).toEqual([]);
  });
});

describe("what a message has attached", () => {
  it("has the sessions that were typed, and not those that were pasted", () => {
    const it = draft();
    it.type('Ask &"Rate limiter" ');
    it.type('Ask &"Rate limiter" &01K3TA', "pasted");
    expect(it.own.named(it.text).map((one) => one.path)).toEqual(["Rate limiter"]);
    expect(it.own.loadOf(it.text).expand).toEqual([{ start: 4, end: 19 }]);
  });
  it("is what its text names", async () => {
    const it = draft();
    it.type("look at @shot.png and @src/a.rs:2-3 or @gone");
    await it.own.look(it.text);
    expect(tags(it.own, it.text)).toEqual(["@shot.png", "@src/a.rs:2-3"]);
    const { files, excerpts, expand } = it.own.loadOf(it.text);
    expect(files.map((one) => one.data)).toEqual(["iVBORw0KGgoB"]);
    expect(excerpts).toEqual([{ path: "src/a.rs", first: 2, last: 3, text: "two\nthree" }]);
    // Servo says itself that there is no such file.
    expect(expand).toEqual([{ start: 39, end: 44 }]);
    await it.own.look(it.text);
    expect(it.asked).toHaveLength(3);

    const without = it.own.without(it.text, it.own.of(it.text)[0]!);
    expect(without).toBe("look at and @src/a.rs:2-3 or @gone");
    it.type(without);
    expect(tags(it.own, it.text)).toEqual(["@src/a.rs:2-3"]);
    it.type("look at @shot.png and @src/a.rs:2-3 or @gone", "undone");
    expect(tags(it.own, it.text)).toHaveLength(2);
  });

  it("counts the bytes of a text and not its characters", () => {
    const it = draft();
    it.type("größer 🎈 @src/a.rs.");
    expect(it.own.loadOf(it.text).expand).toEqual([{ start: 14, end: 24 }]);
  });

  it("says where its skills are, but for one that was pasted or is in the name of a file", () => {
    const it = draft();
    it.type('grün /a, @x.rs "/b" /b and @"y /a z"');
    const skills = it.own.skillsIn(it.text, (name) => name === "a" || name === "b");
    expect(it.own.loadOf(it.text, skills).expand).toEqual([{ start: 6, end: 8 }, { start: 10, end: 15 }, { start: 21, end: 23 }, { start: 28, end: 37 }]);
    it.type("use ");
    it.type("use /a ", "pasted");
    it.type("use /a and /b");
    expect(it.own.skillsIn(it.text, () => true).map((one) => one.name)).toEqual(["b"]);
  });

  it("does not take what was pasted for a name, also after undoing", async () => {
    const it = draft();
    it.type("read ");
    it.type("read @src/a.rs", "pasted");
    await it.own.look(it.text);
    expect(it.asked).toEqual([]);
    expect(it.own.loadOf(it.text).expand).toEqual([]);
    const pasted = it.text;
    it.type("read ");
    it.type(pasted, "undone");
    expect(it.own.loadOf(it.text).expand).toEqual([]);
    it.type("read ");
    it.type(pasted);
    expect(it.own.loadOf(it.text).expand).toHaveLength(1);
  });

  it("names a file from elsewhere only for the message that it was typed for", async () => {
    const it = draft();
    it.type("@/else/shot.png @../x @src/a.rs", "back");
    await it.own.look(it.text);
    expect(it.asked).toEqual(["src/a.rs"]);
  });

  it("tells files of one name apart, and sends each that is named", async () => {
    const it = draft();
    await it.add({ path: "shot.png" }, { path: "/else/shot.png" });
    await it.add({ name: "image.png", bytes: png(3) }, { name: "", bytes: png(3) });
    expect(it.text).toBe("@shot.png @else/shot.png @pasted-1.png @pasted-2.png ");
    expect(it.own.loadOf(it.text).files.map((one) => one.tag)).toEqual(["@shot.png", "@else/shot.png", "@pasted-1.png", "@pasted-2.png"]);
    expect(it.own.loadOf(it.text).expand).toEqual([]);
    expect(it.own.forDisk(it.text)).toBe("@shot.png ");
  });

  it("is nothing when one of the files can't be read", async () => {
    const it = draft();
    await expect(it.add({ path: "shot.png" }, { path: "gone" })).rejects.toThrow("there is no gone");
    await expect(it.add({ name: "a.zip", bytes: new Uint8Array(3) })).rejects.toThrow("a.zip can't be attached");
    expect([it.text, it.own.isReading]).toEqual(["", false]);
  });

  it("takes the text of a file that a browser gives without its path", async () => {
    const it = draft();
    const bytes = new TextEncoder().encode("one\ntwo\n");
    await it.add({ name: "a.rs", bytes }, { name: 'b".md', bytes });
    expect(it.own.loadOf(it.text).excerpts).toEqual([
      { path: "/uploaded/a.rs", first: 1, last: 2, text: "one\ntwo\n" }, { path: "/uploaded/b_.md", first: 1, last: 2, text: "one\ntwo\n" },
    ]);
    expect(it.own.loadOf(it.text).expand).toEqual([]);
  });

  it("comes back with a message, beside what the draft has by now", async () => {
    const sent = draft();
    await sent.add({ name: "", bytes: png(1) });
    sent.type(`${sent.text}and `);
    sent.type(`${sent.text}@src/a.rs`, "pasted");
    const now = draft();
    await now.add({ name: "", bytes: png(2) });
    const text = now.own.before(now.text, sent.text, sent.own);
    expect(text).toBe("@pasted-1-2.png and @src/a.rs\n\n@pasted-1.png ");
    expect(now.own.of(text).map((one) => one.data!.slice(-1))).toEqual(["B", "C"]);
    expect(now.own.loadOf(text).expand).toEqual([]);
  });

  it("goes with what a command makes of its words, and names nothing in the command's own", async () => {
    const it = draft();
    it.type("/fix @shot.png and @src/a.rs");
    await it.own.look(it.text);
    const text = "Do as @src/a.rs says.\n\nARGUMENTS: @shot.png and @src/a.rs";
    const { files, expand } = it.own.asArguments(text, "@shot.png and @src/a.rs").loadOf(text);
    expect([files.map((one) => one.tag), expand]).toEqual([["@shot.png"], [{ start: 48, end: 57 }]]);
  });

  it("is taken from Servo when another window sent it", () => {
    const { own } = draft();
    const excerpt = { path: "src/a.rs", first: 2, last: 2, text: "two" };
    const text = own.took({
      text: "see @a.rs:2 and @src/a.rs not @b", expand: [{ start: 16, end: 25 }], excerpts: [excerpt],
      attachments: [{ attachment_id: "f1", name: "shot.png", kind: "image/png" }],
    });
    expect(text).toBe("see @a.rs:2 and @src/a.rs not @b @shot.png");
    const { files, excerpts, expand } = own.loadOf(text);
    expect([files.map((it) => it.staged), excerpts, expand]).toEqual([["f1"], [excerpt], [{ start: 16, end: 25 }]]);
  });

  it("is what terminals showed, apart from the owner's words, and comes back from Servo with its name", () => {
    const { own } = draft();
    const [one, two] = [own.addText("ok"), own.addText("FAILED")];
    expect([one, two]).toEqual(["@terminal", "@terminal-2"]);
    const text = `Why ${two} after ${one}?`;
    const beside = [{ from: "terminal-2", text: "FAILED" }, { from: "terminal", text: "ok" }];
    expect(own.loadOf(text)).toEqual({ files: [], excerpts: [], expand: [], beside });
    expect(own.loadOf("Why?").beside).toEqual([]);
    const other = draft().own;
    expect(other.took({ text, beside })).toBe(text);
    const third = draft().own;
    third.took({ text: "Fix it", beside: [{ from: "Notes", text: "One" }] });
    expect(third.quotes).toEqual([{ from: "Notes", text: "One" }]);
    expect(other.loadOf(text).beside).toEqual(beside);
  });
});

describe("the icon of a file", () => {
  it("is there for each name", () => {
    const icons = fileURLToPath(new URL("../node_modules/material-icon-theme/icons/", import.meta.url));
    for (const path of ["a.rs", "src/App.TSX", "Cargo.lock", ".github/workflows/ci.yml", "a.test.ts", "x", "README.md"]) {
      const { dark, light } = iconOf(path);
      for (const name of light ? [dark, light] : [dark])
        expect(existsSync(`${icons}${name}.svg`) || existsSync(`${icons}${name}.clone.svg`), name).toBe(true);
    }
    expect(iconOf("a.test.ts").dark).not.toBe(iconOf("a.ts").dark);
    expect(iconOf("a.unheard").dark).toBe(iconOf("b").dark);
  });
});
