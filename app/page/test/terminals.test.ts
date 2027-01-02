import { afterEach, describe, expect, it, vi } from "vitest";
import { type Heard, Marks, asTyped, type Shells, Terminals, isOfApp, shortened, typedBy } from "../src/model/terminals";

/** Shells that only write down what they are told. */
function shells() {
  const calls: string[] = [];
  const says: ((it: Heard) => void)[] = [];
  const of: Shells = {
    shell: "zsh",
    open: async (folder, columns, rows, heard) => {
      const n = says.push(heard);
      calls.push(`${n} opens ${folder} ${columns}x${rows}`);
      const told = (what: string) => () => void calls.push(`${n} ${what}`);
      return { write: (text) => void calls.push(`${n} gets ${text}`), taken: told("taken"), resize: told("resize"), close: told("closes") };
    },
  };
  return { calls, says, all: new Terminals(of, () => "/work") };
}
async function begun(count: number) {
  const it = shells();
  for (let n = 0; n < count; n += 1) {
    it.all.plus();
    await it.all.shown!.begin(80, 24);
  }
  return it;
}

describe("the terminals of a session", () => {
  it("begin with one, and keep it while the panel shows something else", () => {
    const { all } = shells();
    all.opened();
    all.opened();
    expect(all.all).toHaveLength(1);
    expect(all.shown!.name).toBe("zsh");
  });

  it("are named after what runs, until the owner names them", async () => {
    const { all, says } = await begun(1);
    const it = all.shown!;
    says[0]!({ runs: "cargo run" });
    expect([it.name, all.running.length]).toEqual(["cargo run", 1]);
    it.rename(" server ");
    says[0]!({ runs: null });
    expect([it.name, all.running.length]).toEqual(["server", 0]);
    it.rename("");
    expect(it.name).toBe("zsh");
  });

  it("ask before one closes in which something runs, and not after that ended", async () => {
    const { all, calls, says } = await begun(2);
    const [first, second] = all.all;
    says[0]!({ runs: "sleep" });
    all.close(first!);
    expect([all.shown, first!.isAsked, all.all.length]).toEqual([first, true, 2]);
    says[0]!({ runs: null });
    expect(first!.isAsked).toBe(false);
    all.close(first!);
    expect([all.shown, all.all]).toEqual([second, [second]]);
    expect(calls).toContain("1 closes");
  });

  it("know that something runs before its name is known", async () => {
    const { all } = await begun(1);
    all.shown!.marks(true);
    all.close(all.shown!);
    expect(all.shown!.isAsked).toBe(true);
  });

  it("take the place of the one they are dragged to", async () => {
    const { all } = await begun(3);
    const [a, b, c] = all.all;
    all.move(a!, c!);
    expect(all.all).toEqual([b, c, a]);
    all.move(a!, b!);
    expect(all.all).toEqual([a, b, c]);
  });

  it("leave with their shell, and take the keyboard only when they had it", async () => {
    const { all, says } = await begun(2);
    all.hasKeys();
    all.shown!.isTypedIn = true;
    all.shown!.drawn = { hasFocus: false, end() {} };
    says[1]!({ over: true });
    expect([all.all.length, all.wantsKeys]).toEqual([1, false]);
    all.shown!.isTypedIn = true;
    all.plus();
    await all.shown!.begin(80, 24);
    all.shown!.isTypedIn = true;
    all.shown!.drawn = { hasFocus: true, end() {} };
    all.hasKeys();
    says[2]!({ over: true });
    expect(all.wantsKeys).toBe(true);
  });

  it("stay when their shell ends at once, to say so", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    try {
      const { all, says } = await begun(2);
      says[0]!({ over: true });
      expect(all.all[0]!.problem).toBe("The shell ended as soon as it began");
      vi.advanceTimersByTime(3_000);
      says[1]!({ over: true });
      expect(all.all).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("close a shell that only began after its tab was closed", async () => {
    const { all, calls } = shells();
    all.plus();
    const begins = all.shown!.begin(80, 24);
    all.drop(all.shown!);
    await begins;
    expect(calls).toEqual(["1 opens /work 80x24", "1 closes"]);
  });
});

describe("what a shell shows", () => {
  const bytes = new TextEncoder().encode("a\x1b]133;A\x07$ \x1b]133;B\x07ls\x1b]133;C\x1b\\\x1b]0;133;A\x07x\x1b[1mé\x1b]133;D;1\x07");
  const found = (sizes: number) => {
    const marks = new Marks();
    const all: string[] = [];
    for (let from = 0; from < bytes.length; from += sizes)
      for (const { at, is } of marks.in(bytes.subarray(from, from + sizes))) all.push(`${is}${from + at}`);
    return all;
  };
  it("has its marks found wherever it is cut", () => {
    const whole = found(bytes.length);
    expect(whole.map((it) => it[0])).toEqual(["A", "B", "C", "D"]);
    expect(whole.at(-1)).toBe(`D${bytes.length}`);
    for (let size = 1; size < bytes.length; size += 1) expect(found(size), `${size} at a time`).toEqual(whole);
  });

  it("is shortened in its middle", () => {
    const lineAt = (n: number) => `line ${n}`;
    expect(shortened(3, lineAt)).toBe("line 0\nline 1\nline 2");
    const lines = shortened(1_000, lineAt, 100).split("\n");
    expect([lines[0], lines.at(-1)]).toEqual(["line 0", "line 999"]);
    expect(lines.find((it) => it.startsWith("["))).toBe(`[${1_000 - (lines.length - 1)} lines are left out here]`);
  });
});

it("leaves shortcuts with ⌘ to the app, and types what Option makes on a Mac", () => {
  const key = (key: string, more: object = {}) => ({ key, code: "", altKey: false, ctrlKey: false, metaKey: false, ...more });
  expect(typedBy(key("@", { altKey: true }), true)).toBe("@");
  expect(typedBy(key("@", { altKey: true }), false)).toBeNull();
  expect(typedBy(key("ArrowLeft", { altKey: true }), true)).toBeNull();
  expect(isOfApp(key("k", { metaKey: true }))).toBe(true);
  expect(isOfApp(key("`", { ctrlKey: true, code: "Backquote" }))).toBe(true);
  expect(isOfApp(key("c", { ctrlKey: true }))).toBe(false);
});

describe("commands that are put at a prompt", () => {
  afterEach(() => void vi.useRealTimers());
  const drawn = (takesPaste: boolean) => ({ hasFocus: false, takesPaste, end: () => {} });

  it("never run by themselves", () => {
    expect(asTyped("a\nb\n", true)).toBe("\x1b[200~a\rb\x1b[201~");
    expect(asTyped("a\r\nb\n\n", false)).toBe("a\x16\nb");
    // Keys in them would end what is pasted, or press Return.
    expect(asTyped("a\x1b[201~\x03\x9bb", true)).toBe("\x1b[200~a[201~b\x1b[201~");
    expect(asTyped("a\rb", false)).toBe("a\x16\nb");
  });

  it("wait for the prompt, and for a shell that says that it takes them as pasted", async () => {
    const { all, calls } = await begun(1);
    const it = all.shown!;
    it.drawn = drawn(false);
    it.puts("ls");
    expect(calls).not.toContainEqual(expect.stringContaining("gets"));
    it.marks(false);
    it.drawn = drawn(true);
    it.gives();
    it.gives();
    expect(calls.filter((one) => one.includes("gets"))).toEqual(["1 gets \x1b[200~ls\x1b[201~"]);
  });

  it("come a moment after the prompt of a shell that does not", async () => {
    const { all, calls } = await begun(1);
    vi.useFakeTimers();
    all.shown!.drawn = drawn(false);
    all.shown!.marks(false);
    all.puts("a\nb");
    expect(calls).not.toContain("1 gets a\x16\nb");
    vi.advanceTimersByTime(1000);
    expect(calls).toContain("1 gets a\x16\nb");
  });

  it("go where nothing runs, or to a new one", async () => {
    const { all, says } = await begun(2);
    const [first, second] = all.all;
    says[1]!({ runs: "sleep" });
    all.puts("ls");
    expect(all.shown).toBe(first);
    says[0]!({ runs: "sleep" });
    all.puts("ls");
    expect([all.all.length, all.shown === first, all.shown === second]).toEqual([3, false, false]);
  });
});
