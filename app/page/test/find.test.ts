import type * as Servo from "servo-protocol";
import { describe, expect, test } from "vitest";
import { Find } from "../src/model/find";
import { FullOutput } from "../src/model/output";
import { finderOf, saidIn, sandboxed, termOf, wordsOf } from "../src/model/said";
import { Problem } from "../src/model/server";
import { Transcript } from "../src/model/transcript";
import { until } from "./world";

const block = (order: number, content: object, more: object = {}): Servo.Block =>
  ({ id: `0.${order}`, order, state: "done", text: `text ${order}`, ...content, ...more }) as Servo.Block;
const reply = (order: number, markdown: string) => block(order, { kind: "reply", markdown });
const command = (order: number, end: string) =>
  block(order, { kind: "command", command: "make", ran: "ok", description: "Build it", output: { bytes: 1, end } }, { folds: true, counts: { commands: 1 } });

/** A conversation with `loaded` in it and `older` pages behind that, the newest first. */
function search(loaded: Servo.Block[], older: Servo.Block[][] = []) {
  const transcript = new Transcript(false);
  transcript.show(loaded, older.length > 0);
  const asked: string[] = [];
  const pages = [...older];
  const find = new Find(transcript, async (before) => {
    asked.push(before);
    const blocks = pages.shift();
    if (!blocks) throw new Error("gone");
    return { blocks, older: pages.length > 0 };
  });
  const done = () => until("all is read", () => !find.isReading);
  const at = () => find.now && `${find.now.order}#${find.now.nth} ${find.place}/${find.count}`;
  return { transcript, find, asked, done, at };
}

describe("what can be found", () => {
  test("is the text as it is drawn", () => {
    expect(wordsOf("A **bold** `word` and [a link](http://x.y).\n\n- one\n- two").split("\0").filter(Boolean)).toEqual(["A bold word and a link.", "one", "two"]);
    const found = saidIn(command(1, "\x1b[31mred\x1b[0m\n"));
    expect(found).toBe("Build it\0make\0red");
    expect(saidIn(reply(1, " "))).toBe("");
  });
  test("is in any case, over a line break, and not over two paragraphs", () => {
    const count = (text: string, markdown: string) => wordsOf(markdown).match(finderOf(text)!)?.length ?? 0;
    expect(count("two words", "Two\nWORDS and two  words")).toBe(2);
    expect(count("one two", "one\n\ntwo")).toBe(0);
    expect(count("a.b(", "a.b( axb(")).toBe(1);
    expect(finderOf("  ")).toBeNull();
  });
});

describe("the search in a conversation", () => {
  test("begins at the newest, goes to older ones, and comes round", async () => {
    const { find, done, at } = search([reply(1, "key"), reply(2, "no"), reply(3, "key and key")]);
    find.open(Infinity);
    find.look("KEY");
    await done();
    const seen = [at()];
    for (let n = 0; n < 3; n += 1) {
      find.go(1);
      seen.push(at());
    }
    expect(seen).toEqual(["3#1 1/3", "3#0 2/3", "1#0 3/3", "3#1 1/3"]);
    find.go(-1);
    expect(at()).toBe("1#0 3/3");
  });
  test("begins at what the owner sees", async () => {
    const { find, done, at } = search([reply(1, "key"), reply(2, "key"), reply(3, "key")]);
    find.open(2, "key");
    await done();
    expect(at()).toBe("2#0 2/3");
  });
  test("goes through the older pages without loading them", async () => {
    const { find, done, at, asked, transcript } = search([reply(20, "no")], [[reply(10, "key"), reply(11, "no")], [reply(1, "key")]]);
    find.open(Infinity, "key");
    await done();
    expect(asked).toEqual(["0.20", "0.10"]);
    expect(at()).toBe("10#0 1/2");
    expect(transcript.rows.length).toBe(1);
  });
  test("begins where the search of all sessions led, also before anything is loaded", async () => {
    const { find, done, at, asked, transcript } = search([], [[reply(4096 + 2, "a key"), reply(2 * 4096, "no")], []]);
    find.openAt(1, 'a "key"');
    transcript.show([reply(3 * 4096, "key")], true);
    await done();
    expect(asked[0]).toBe(`0.${3 * 4096}`);
    expect(find.text).toBe("key");
    expect(at()).toBe("4098#0 2/2");
  });
  test("looks for the longest of several words, or of what is in quotes", () => {
    expect(["take token", 'the "last token" bucket', "key", '"half open', ""].map(termOf)).toEqual(["token", "last token", "key", "half open", ""]);
  });
  test("says when older ones could not be read", async () => {
    const { find, done, at } = search([reply(20, "key")], [[reply(10, "key")]]);
    find.open(Infinity, "key");
    await done();
    expect([at(), find.isCut]).toEqual(["20#0 1/2", false]);
    const broken = search([reply(20, "key")]);
    broken.transcript.show([reply(20, "key")], true);
    broken.find.open(Infinity, "key");
    await broken.done();
    expect([broken.at(), broken.find.isCut]).toEqual(["20#0 1/1", true]);
  });
  test("stays where it is when something new comes", async () => {
    const { find, done, at, transcript } = search([reply(1, "key"), reply(2, "key")]);
    find.open(Infinity, "key");
    await done();
    transcript.put(reply(3, "key"));
    await done();
    expect(at()).toBe("2#0 2/3");
    transcript.remove("0.2");
    transcript.put(reply(4, "no"));
    await done();
    expect(at()).toBe("1#0 2/2");
  });
});

describe("a block that is shown", () => {
  const open = (it: Transcript) => it.rows.filter((row) => row.kind === "block" && row.isOpen).map((row) => row.order);
  test("stands open in its fold until another one is", () => {
    const it = new Transcript(false);
    it.show([command(1, "a"), command(2, "b"), reply(3, "x"), command(4, "c"), command(5, "d")], false);
    it.peek(2);
    expect([it.rows.length, open(it)]).toEqual([5, [2]]);
    it.peek(5);
    expect(open(it)).toEqual([5]);
    it.keepPeek();
    it.peek(null);
    expect(open(it)).toEqual([5]);
  });
  test("can be closed", () => {
    const it = new Transcript(false);
    it.show([command(1, "a"), command(2, "b")], false);
    it.peek(1);
    it.toggle(it.rows[0]!.id);
    expect(it.rows.length).toBe(1);
  });
  test("is open too where every output is", () => {
    const it = new Transcript(false);
    it.detail = { commands: "output", folds: false };
    it.show([command(1, "a")], false);
    it.toggle(it.rows[0]!.id);
    expect(open(it)).toEqual([]);
    it.peek(1);
    expect(open(it)).toEqual([1]);
  });
});

describe("all that a command printed", () => {
  const parts = (...texts: string[]) => {
    const offsets: number[] = [];
    const all = new FullOutput(async (offset) => {
      offsets.push(offset);
      const text = texts[offset];
      if (text === undefined) throw new Problem("The output was removed");
      return { bytes: 99, text, ...(offset + 1 < texts.length ? { next: offset + 1 } : {}) };
    });
    return { all, offsets };
  };
  test("is put together from its parts, also in the middle of a line", async () => {
    const { all, offsets } = parts("one\ntwo\n", "thr", "ee\nfour\n");
    await all.go();
    expect([all.whole, all.lines, all.next, offsets]).toEqual(["one\ntwo\nthree\nfour", 4, null, [0, 1, 2]]);
  });
  test("can be searched, from the piece in view on", async () => {
    const line = (n: number) => `line ${n}${n % 100 ? "" : " key"}`;
    const { all } = parts(`${Array.from({ length: 500 }, (_, n) => line(n)).join("\n")}\n`);
    await all.go();
    expect(all.pieces.length).toBe(3);
    all.look("KEY", 1);
    expect([all.count, all.place, all.now]).toEqual([5, 3, { piece: 1, nth: 0 }]);
    all.step(-1);
    expect(all.now).toEqual({ piece: 0, nth: 1 });
    all.look("nothing", 0);
    expect([all.count, all.place, all.now]).toEqual([0, 0, null]);
  });
  test("says why it can't be read, and goes on from there", async () => {
    const { all } = parts();
    await all.go();
    expect([all.problem?.message, all.isReading, all.next]).toEqual(["The output was removed", false, 0]);
  });
});

describe("what Servo says of the sandbox before an output", () => {
  const AGAIN = "This is the result of running the whole command a second time with";
  test("one that ran again", () => {
    const note = `[sandbox denied: file-read-metadata /a/b. c, file-read-data /d, and 60 more. ${AGAIN} no sandbox.]`;
    expect(sandboxed(`${note}\nServo doctor: fail\n[sandbox]`)).toEqual({ says: "Ran again without the sandbox, which refused it 62 times", note, rest: "Servo doctor: fail\n[sandbox]" });
    expect(sandboxed(`[sandbox denied: network-outbound *:443. ${AGAIN} network access to a.com.]\n`).says).toBe("Ran again with more access, after the sandbox refused it once");
  });
  test("one that did not, after others", () => {
    const first = "[sandbox denied: file-write-create /a. The user allowed it, and this is the result of running the whole command again.]";
    const last = "[sandbox denied: file-write-create /b. Not rerun: refused by the user.]";
    expect(sandboxed(`${first}\n${last}`)).toEqual({ says: "The sandbox refused it 2 times", note: `${first}\n${last}`, rest: "" });
  });
  test("one that the owner was not asked about", () =>
    expect(sandboxed("[sandbox denied: file-read-data /a. The user was not asked, because the line ended without an error. Run that command by itself to ask them.]\nok")).toMatchObject({ says: "The sandbox refused it once", rest: "ok" }));
  test("any other output stays as it is", () => {
    for (const text of ["", "done", "a\n[sandbox denied: x. y.]", "[sandbox denied: cut of"]) expect(sandboxed(text)).toEqual({ says: null, note: "", rest: text });
  });
});
