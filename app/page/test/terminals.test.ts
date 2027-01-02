import { afterEach, describe, expect, it, vi } from "vitest";
import { type Heard, Marks, pasted, type Shells, Terminals, shortened, typedBy } from "../src/model/terminals";
import { isOfApp } from "../src/model/keys";

/** Shells that only write down what they are told. */
function shells() {
  const calls: string[] = [];
  const says: ((it: Heard) => void)[] = [];
  const of: Shells & { shell: string } = {
    shell: "zsh",
    open: async (folder, columns, rows, heard) => {
      const n = says.push(heard);
      calls.push(`${n} opens ${folder} ${columns}x${rows}`);
      const told = (what: string) => () => void calls.push(`${n} ${what}`);
      return { write: (text) => void calls.push(`${n} gets ${text}`), taken: told("taken"), resize: told("resize"), close: told("closes") };
    },
  };
  return { calls, says, of, all: new Terminals(of, () => "/work") };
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
    all.shown!.marks("C");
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
  const bytes = new TextEncoder().encode("a\x1b]133;A\x07$ \x1b]133;B\x07ls\x1b]133;C\x1b\\\x1b]0;133;A\x07x\x1b[1mé\x1b]133;D;1\x07\x1b[?2004h\x1b[?2004l\x1b[?25h");
  const found = (sizes: number) => {
    const marks = new Marks();
    const all: string[] = [];
    for (let from = 0; from < bytes.length; from += sizes)
      for (const { at, is } of marks.in(bytes.subarray(from, from + sizes))) all.push(`${is}${from + at}`);
    return all;
  };
  it("has its marks found wherever it is cut", () => {
    const whole = found(bytes.length);
    expect(whole.map((it) => it[0])).toEqual(["A", "B", "C", "D", "+", "-"]);
    expect(whole.at(-1)).toBe(`-${bytes.length - 6}`);
    for (let size = 1; size < bytes.length; size += 1) expect(found(size), `${size} at a time`).toEqual(whole);
  });

  it("has the exit code of what ended", () => {
    const codeOf = (said: string) => new Marks().in(new TextEncoder().encode(said))[0]!.code;
    expect([codeOf("\x1b]133;D;130\x07"), codeOf("\x1b]133;D\x07"), codeOf("\x1b]133;D;no\x07")]).toEqual([130, undefined, undefined]);
  });

  it("has a mark with a long command behind it", () => {
    const long = new TextEncoder().encode(`\x1b]133;C;cmdline_url=${"x".repeat(5_000)}\x07a`);
    expect(new Marks().in(long)).toEqual([{ at: long.length - 1, is: "C" }]);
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
  expect(isOfApp(key("k", { metaKey: true }), true)).toBe(true);
  expect(isOfApp(key("`", { ctrlKey: true, code: "Backquote" }), true)).toBe(true);
  expect(isOfApp(key("c", { ctrlKey: true }), true)).toBe(false);
  expect(isOfApp(key("c", { ctrlKey: true }), false)).toBe(false);
  expect(isOfApp(key("C", { ctrlKey: true, shiftKey: true }), false)).toBe(true);
});

describe("commands that are put at a prompt", () => {
  afterEach(() => void vi.useRealTimers());
  const gets = (calls: string[]) => calls.filter((one) => one.includes("gets")).map((one) => one.slice(7));

  it("have no keys in them", () => {
    expect(pasted("a\r\nb\n")).toBe("\x1b[200~a\rb\x1b[201~");
    // These would end what is pasted, or stop a command.
    expect(pasted("a\x1b[201~\x03\x9bb")).toBe("\x1b[200~a[201~b\x1b[201~");
  });

  it("wait until the prompt says that it takes them as pasted, however slow it is", async () => {
    const { all, calls } = await begun(1);
    vi.useFakeTimers();
    const it = all.shown!;
    it.pastes(true);
    all.puts("a\nb");
    it.marks("D");
    it.marks("A");
    vi.advanceTimersByTime(60_000);
    expect([gets(calls), it.cantTake]).toEqual([[], true]);
    it.pastes(true);
    expect([gets(calls), it.cantTake]).toEqual([["\x1b[200~a\rb\x1b[201~"], false]);
    it.pastes(true);
    all.puts("c");
    expect(gets(calls)).toEqual(["\x1b[200~a\rb\x1b[201~", "\x1b[200~\rc\x1b[201~"]);
  });

  it("do not trust what a command left behind", async () => {
    const { all, calls } = await begun(1);
    vi.useFakeTimers();
    all.shown!.marks("C");
    all.shown!.pastes(true);
    all.shown!.marks("D");
    all.puts("a\nb");
    vi.advanceTimersByTime(60_000);
    expect(gets(calls)).toEqual([]);
  });

  it("of one line go to any shell, and all that were asked for before it was ready", async () => {
    const { all, calls } = await begun(2);
    vi.useFakeTimers();
    all.puts("a\tb");
    vi.advanceTimersByTime(5_000);
    expect(gets(calls)).toEqual(["a  b"]);
    all.pick(all.all[0]!);
    all.puts("c");
    all.puts("d");
    all.shown!.pastes(true);
    expect(gets(calls)).toHaveLength(1);
    all.shown!.marks("D");
    all.shown!.pastes(true);
    expect(gets(calls).at(-1)).toBe("\x1b[200~c\rd\x1b[201~");
  });
});

describe("a command that the owner asked for", () => {
  afterEach(() => void vi.useRealTimers());

  it("runs at once in place of what was typed, and says how it goes", async () => {
    const { all, calls, says } = await begun(1);
    const it = all.shown!;
    const heard: string[] = [];
    it.follower = { shows: (bytes) => heard.push(new TextDecoder().decode(bytes)), begins: () => heard.push("begins"), ends: (code) => heard.push(`ends ${code}`), leaves: () => heard.push("leaves") };
    it.runsNow("npm run dev");
    it.marks("D", 0);
    it.pastes(true);
    expect(calls.at(-1)).toBe(`1 gets \x15${pasted("npm run dev")}\r`);
    it.marks("C");
    says[0]!(new TextEncoder().encode("ready"));
    it.marks("D", 3);
    says[0]!({ over: true });
    expect(heard).toEqual(["begins", "ready", "ends 3", "leaves"]);
  });

  it("waits while the shell still reads the owner's own files", async () => {
    vi.useFakeTimers();
    const { all, calls, says } = await begun(1);
    says[0]!({ runs: "brew" });
    all.shown!.runsNow("make");
    vi.advanceTimersByTime(60_000);
    says[0]!({ runs: null });
    vi.advanceTimersByTime(5_000);
    expect(calls).toHaveLength(1);
    const heard: string[] = [];
    all.shown!.follower = { shows: () => {}, begins: () => heard.push("begins"), ends: () => heard.push("ends"), leaves: () => {} };
    all.shown!.marks("C");
    all.shown!.marks("D", 0);
    expect(heard).toEqual([]);
    all.shown!.pastes(true);
    expect(calls.at(-1)).toContain("make");
  });

  it("runs in a shell without marks, which only says what runs", async () => {
    vi.useFakeTimers();
    const { all, calls, says, of } = await begun(1);
    of.shell = "sh";
    const heard: string[] = [];
    all.shown!.follower = { shows: () => {}, begins: () => heard.push("begins"), ends: (code) => heard.push(`ends ${code}`), leaves: () => {} };
    all.shown!.runsNow("make");
    vi.advanceTimersByTime(10_000);
    expect(calls.at(-1)).toBe("1 gets \x15make\r");
    says[0]!({ runs: "make" });
    says[0]!({ runs: null });
    expect(heard).toEqual(["begins", "ends null"]);
  });
});
