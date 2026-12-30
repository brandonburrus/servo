import type * as Servo from "servo-protocol";
import { readFileSync, writeFileSync, rmSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { type Edit, Edits } from "../src/model/edits";
import { hunkBetween, joined } from "../src/model/line-diff";
import { HIDDEN_ONES, isHidden } from "../src/model/seen";
import { Problem, type Server } from "../src/model/server";
import { SERVO, World, until } from "./world";

/** What the owner types: `words` at the start. */
const type = (it: Edit, words: string) => it.restore(words + it.text);
const open = (text: string, hash: string | null = "1", server: Server = { ask: () => new Promise(() => {}) } as unknown as Server) => {
  const edits = new Edits(() => server);
  return { edits, it: edits.read("/w", "a.ts", text, hash, false) };
};
/** A server that answers `files.write` so. */
const says = (answer: () => Promise<Servo.WrittenFile>) => {
  const asked: Servo.WriteFile[] = [];
  return { asked, server: { ask: (_: string, params: Servo.WriteFile) => (asked.push(params), answer()) } as unknown as Server };
};
const plain = (diff: ReturnType<Edit["compared"]>) => diff?.lines.map((it) => `${it.side === "before" ? "-" : it.side === "after" ? "+" : " "}${it.text}`);

describe("a file that is edited", () => {
  test("is saved by itself, over the text that it was made of", async () => {
    let done!: (it: Servo.WrittenFile) => void;
    const { asked, server } = says(() => new Promise((answer) => (done = answer)));
    const { edits, it } = open("one\n", "1", server);
    type(it, "zero\n");
    expect([it.isUnsaved, it.isStuck]).toEqual([true, false]);
    await until("it is saved", () => asked.length === 1);
    expect(asked).toEqual([{ root: "/w", path: "a.ts", text: "zero\none\n", sha256: "1" }]);
    // The owner goes on typing before the answer comes.
    type(it, "more\n");
    done({ sha256: "2" });
    await until("the rest is saved", () => asked.length === 2);
    done({ sha256: "3" });
    await until("nothing is left", () => !it.isUnsaved);
    expect(asked[1]).toEqual({ root: "/w", path: "a.ts", text: "more\nzero\none\n", sha256: "2" });
    expect([it.hash, edits.unsaved]).toEqual(["3", {}]);
  });

  test("keeps the ends of its lines", () => {
    for (const text of ["a\r\nb\r\n", "a\nb", "a\r\nb\nc\r", "", "\r\n", "\ufeffa\rb"]) {
      const { it } = open(text);
      expect(it.text).toBe(text);
      type(it, "x");
      expect(it.text).toBe(`x${text}`);
    }
  });

  test("has both changes when they are in different lines", () => {
    const { it } = open("one\ntwo\nthree\nfour\n");
    it.take("one\nTWO\nthree\nfour\n", "2", true);
    expect([it.text, it.isUnsaved]).toEqual(["one\nTWO\nthree\nfour\n", false]);
    type(it, "mine\n");
    it.take("one\nTWO\nthree\n4\nfive\n", "3", true);
    expect([it.text, it.theirs, it.isUnsaved, it.hash]).toEqual(["mine\none\nTWO\nthree\n4\nfive\n", null, true, "3"]);
  });

  test("asks when both changed the same lines, and saves nothing until then", async () => {
    const { asked, server } = says(async () => ({ sha256: "9" }));
    const { it } = open("one\ntwo\n", "1", server);
    type(it, "mine ");
    it.take("ONE\ntwo\n", "2", true);
    expect(it.theirs).toEqual({ text: "ONE\ntwo\n", hash: "2", isServo: true });
    expect([it.isStuck, plain(it.compared())]).toEqual([true, ["-ONE", "+mine one", " two"]]);
    await it.save();
    expect(asked).toEqual([]);
    // Servo put it back, and changed it again.
    it.take("one\ntwo\n", "1", true);
    expect(it.theirs).toBeNull();
    it.take("ONE\ntwo\n", "2", true);
    await it.keepMine();
    expect(asked).toEqual([{ root: "/w", path: "a.ts", text: "mine one\ntwo\n", sha256: "2" }]);
    type(it, "more ");
    it.take("ONE\n", "5", false);
    it.useTheirs();
    expect([it.text, it.isUnsaved, it.hash]).toEqual(["ONE\n", false, "5"]);
    type(it, "same ");
    it.take("same ONE\n", "6", false);
    expect([it.theirs, it.isUnsaved, it.hash]).toEqual([null, false, "6"]);
  });

  test("is written anew when it was deleted meanwhile", async () => {
    const { asked, server } = says(async () => ({ sha256: "2" }));
    const { edits, it } = open("one\n", "1", server);
    expect(edits.gone("/w", "b.ts", false)).toBeNull();
    type(it, "mine\n");
    expect(edits.gone("/w", "a.ts", true)).toBe(it);
    expect(it.theirs?.text).toBeNull();
    await it.keepMine();
    expect(asked[0]).toEqual({ root: "/w", path: "a.ts", text: "mine\none\n" });
    expect(it.isUnsaved).toBe(false);
  });

  test("stays unsaved and says why when it can't be saved", async () => {
    let isFull = true;
    const { it } = open("one\n", "1", says(() => (isFull ? Promise.reject(new Problem("The disk is full")) : Promise.resolve({ sha256: "2" }))).server);
    type(it, "mine\n");
    await it.save();
    expect([it.problem?.message, it.isUnsaved, it.isStuck, it.isSaving]).toEqual(["The disk is full", true, true, false]);
    isFull = false;
    await it.save();
    expect([it.problem, it.isUnsaved]).toEqual([null, false]);
  });

  test("outlives the app while it is not saved", () => {
    const { edits, it } = open("one\n");
    type(it, "mine\n");
    edits.read("/w", "src/b.ts", "b", "1", false);
    const kept = JSON.parse(JSON.stringify(edits.unsaved)) as typeof edits.unsaved;
    expect(kept).toEqual({ "/w/a.ts": { text: "mine\none\n", hash: "1" } });
    const later = new Edits(() => null!);
    later.load(kept);
    expect(later.isStuck("/w", "a.ts")).toBe(true);
    const same = later.read("/w", "a.ts", "one\n", "1", false);
    expect([same.text, same.isUnsaved, same.theirs]).toEqual(["mine\none\n", true, null]);
    expect(later.unsaved).toEqual(kept);
    // Another one wrote it while the app was closed.
    const other = new Edits(() => null!);
    other.load(kept);
    expect(other.read("/w", "a.ts", "two\n", "2", false).theirs?.text).toBe("two\n");
    expect(other.unsaved).toEqual(kept);
    const found = other.of("/w", "a.ts")!;
    found.take("two\nthree\n", "3", false);
    expect(found.theirs?.text).toBe("two\nthree\n");
    found.take("one\n", "1", false);
    expect([found.theirs, found.isUnsaved]).toEqual([null, true]);
    const gone = new Edits(() => null!);
    gone.load(kept);
    expect(gone.gone("/w", "a.ts", false)?.theirs?.text).toBeNull();
  });

  test("gives the lines or the words that are selected", () => {
    const { it } = open("one\ntwo\n\nfour");
    const of = (from: number, to: number) => {
      const found = it.excerpt(from, to, "a.ts");
      return found && [found.name, found.excerpt.text, !!found.excerpt.part];
    };
    expect(of(0, 4)).toEqual(["Line 1", "one", false]);
    expect(of(0, 9)).toEqual(["Lines 1 to 3", "one\ntwo\n", false]);
    expect(of(1, 6)).toEqual(["Lines 1 to 2", "ne\ntw", true]);
    expect(of(3, 7)).toEqual(["Line 2", "two", false]);
    expect(of(9, 13)).toEqual(["Line 4", "four", false]);
    expect(of(2, 2)).toBeNull();
    expect(of(3, 4)).toBeNull();
  });

  test("is colored in pieces that begin where their lines do", () => {
    const { it } = open(`${"let a = 1; // one\n".repeat(6000)}`);
    const lines = it.colors(it.doc, 5000, 5001);
    expect(lines.length).toBeLessThan(6000);
    for (const { from } of lines) expect(it.doc.lineAt(Math.min(from, it.doc.length)).from).toBe(Math.min(from, it.doc.length));
    const line = lines.find((one) => one.from === it.doc.line(5000).from)!;
    expect(line.parts.at(-1)).toEqual({ text: "// one", color: "--kc" });
  });
});

test("two changes are joined unless they meet", () => {
  const base = [..."abcdef"];
  const of = (mine: string, theirs: string) => joined(base, [...mine], [...theirs])?.join("") ?? null;
  expect(of("Abcdef", "abcdeF")).toBe("AbcdeF");
  expect(of("abcdefg", "xabcdef")).toBe("xabcdefg");
  expect(of("acdef", "abcdxef")).toBe("acdxef");
  expect(of("abXdef", "abXdef")).toBe("abXdef");
  expect(of("abXdef", "abYdef")).toBeNull();
  expect(of("abXdef", "abcYef")).toBeNull();
  expect(of("abcdefx", "abcdefy")).toBeNull();
  expect(of("abcdef", "")).toBe("");
});

test("the difference of two texts has the fewest lines, and turns one into the other", () => {
  let seed = 7;
  const random = (most: number) => (seed = (seed * 48271) % 2147483647) % most;
  for (let round = 0; round < 300; round += 1) {
    const old = Array.from({ length: random(12) }, () => "abc"[random(3)]!);
    const now = Array.from({ length: random(12) }, () => "abc"[random(3)]!);
    const { whole, changed } = hunkBetween(old, now);
    expect(whole.lines.filter((it) => it.side !== "after").map((it) => it.text)).toEqual(old);
    expect(whole.lines.filter((it) => it.side !== "before").map((it) => it.text)).toEqual(now);
    const common = old.reduce((rows, a) => now.reduce((row, b, at) => [...row, a === b ? rows[at]! + 1 : Math.max(rows[at + 1]!, row[at]!)], [0]), Array<number>(now.length + 1).fill(0)).at(-1)!;
    expect(whole.lines.filter((it) => it.side === "both")).toHaveLength(common);
    const count = (lines: Servo.DiffLine[]) => lines.filter((it) => it.side !== "both").length;
    expect(changed.reduce((sum, it) => sum + count(it.lines), 0)).toBe(count(whole.lines));
  }
});

test("the editor spells out what can't be seen", () => {
  for (let code = 0; code < 0xe1100; code += 1) {
    if (code >= 0xd800 && code < 0xe000) continue;
    const it = String.fromCodePoint(code);
    HIDDEN_ONES.lastIndex = 0;
    if (HIDDEN_ONES.test(it) !== (isHidden(it) && it !== "\t" && it !== "\n")) throw new Error(`U+${code.toString(16)}`);
  }
});

describe.skipIf(!SERVO)("a file of a project", { timeout: 60_000 }, () => {
  test("is saved by Servo, and not over what another one wrote", () =>
    World.with([], "all", async (world) => {
      const file = join(world.project, "a.txt");
      writeFileSync(file, "one\n");
      const desk = await world.desk();
      const at = desk.newConversation(await desk.add(world.project));
      desk.shows(at);
      const { files } = at;
      const leave = files.watch();
      files.reveal("a.txt");
      await until("it is there", () => files.contentPath === "a.txt");
      const { edit } = files.content as { edit: Edit };
      type(edit, "mine\n");
      await until("it is saved", () => !edit.isUnsaved);
      expect(readFileSync(file, "utf8")).toBe("mine\none\n");
      expect([edit.isUnsaved, edit.theirs]).toEqual([false, null]);
      writeFileSync(file, "theirs\n");
      await until("the app has it", () => edit.text === "theirs\n");
      type(edit, "more\n");
      leave();
      writeFileSync(file, "again\n");
      await edit.save();
      expect([readFileSync(file, "utf8"), edit.theirs?.text, edit.problem]).toEqual(["again\n", "again\n", null]);
      await edit.keepMine();
      expect(readFileSync(file, "utf8")).toBe("more\ntheirs\n");
      type(edit, "x");
      rmSync(file);
      files.watch();
      files.touch();
      await until("it is gone", () => edit.theirs?.text === null);
      files.useTheirs();
      await until("it says so", () => files.content?.is === "failed");
      expect(desk.edits.isStuck(world.project, "a.txt")).toBe(false);
    }));
});
