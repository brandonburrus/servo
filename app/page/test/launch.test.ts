import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Conversation } from "../src/model/conversation";
import type { Desk } from "../src/model/desk";
import type { OwnApp } from "../src/model/host";
import { type KeptLaunch, Launch, Launcher, SHARED, addressIn, fresh, spokenAddress } from "../src/model/launch";
import { type Heard, Terminals } from "../src/model/terminals";

const SCRIPTS = [
  { name: "dev", command: "npm run dev", does: "vite", file: "package.json" },
  { name: "docs", command: "npm run docs", does: "astro dev", file: "docs/package.json", folder: "docs" },
  { name: "Seed", command: "make seed", does: "make seed", file: SHARED },
];
const zed: OwnApp = { path: "/Applications/Zed.app", name: "Zed", icon: null };
const nova: OwnApp = { path: "/Applications/Nova.app", name: "Nova", icon: null };

/** A session in a worktree of `/work`, whose server answers when `answers` says so. */
function session({ hasBrowser = true } = {}) {
  const calls: string[] = [];
  const answers = { answers: true, page: true };
  const says: ((it: Heard) => void)[] = [];
  const terminals = new Terminals({
    shell: "zsh",
    open: async (folder, _columns, _rows, heard) => {
      const n = says.push(heard);
      calls.push(`shell in ${folder}`);
      return { write: (text) => void calls.push(`${n}: ${text}`), taken: () => {}, resize: () => {}, close: () => {} };
    },
  }, () => "/tree");
  const leaves: { address: string }[] = [{ address: "https://getservo.dev/" }];
  const browser = {
    leaves, pick: () => {}, plus: () => leaves[leaves.push({ address: "" }) - 1],
    goes: async (address: string, leaf: { address: string }) => { calls.push(`page ${address}`); leaf.address = address; },
  };
  const at = {
    isChat: false, root: "/work", cwd: "/tree", terminals, viewers: 1, isPanelOpen: true, panelTab: "Files",
    branches: { read: async () => ({ root: "/tree" }) }, ...(hasBrowser ? { browser } : {}),
    showPanel(isOpen: boolean, tab: string) { Object.assign(at, { isPanelOpen: isOpen, panelTab: tab }); },
    puts: (text: string) => calls.push(`field ${text}`), attachText: (text: string) => calls.push(`with ${text}`),
  };
  const kept: KeptLaunch[] = [];
  const desk = {
    server: {
      ask: async (method: string, params: object) => {
        if (method === "scripts.list") return { scripts: SCRIPTS };
        calls.push(`${method} ${JSON.stringify(params)}`);
        return answers;
      },
    },
    host: {
      openLink: (address: string) => calls.push(`link ${address}`),
      apps: { list: async () => [zed], open: async (path: string, folder: string) => void calls.push(`${path} ${folder}`), choose: async () => nova },
    },
    manage: { tell: (said: string) => calls.push(said) },
  } as unknown as Desk;
  const launcher = new Launcher(desk, () => kept.push(launcher.kept));
  Object.assign(desk, { launcher });
  const launch = new Launch(at as unknown as Conversation, desk);
  /** Say what the shell in view prints. */
  const prints = (text: string) => terminals.shown!.follower?.shows(new TextEncoder().encode(text));
  const named = (name: string) => launch.scripts.find((it) => it.name === name)!;
  /** Start a script, up to where its command runs. */
  const starts = async (name: string) => {
    launch.start(named(name));
    const it = terminals.shown!;
    await it.begin(80, 24);
    it.marks("D", 0);
    it.marks("A");
    it.pastes(true);
    it.marks("C");
    return it;
  };
  return { at, launch, launcher, terminals, calls, answers, kept, prints, named, starts, leaves };
}

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

describe("the scripts of a project", () => {
  it("have the last one on the button, and before that the first that is pinned", async () => {
    const { launch, launcher, named, starts } = session();
    await launch.read();
    expect(launch.chosen).toBeNull();
    launch.press();
    expect(launch.open).toBe("scripts");
    launch.pin(named("docs").id);
    expect(launch.chosen!.name).toBe("docs");
    await starts("dev");
    expect([launch.chosen!.name, launch.open]).toEqual(["dev", null]);
    expect(launcher.of("/work")).toEqual({ pins: ["docs/package.json docs"], last: "package.json dev" });
  });

  it("run in a tab with their name and in their folder, and again in the same one", async () => {
    const { launch, terminals, calls, at, starts } = session();
    await launch.read();
    const it = await starts("docs");
    expect([it.name, at.panelTab]).toEqual(["docs", "Terminal"]);
    expect(calls).toContain("shell in /tree/docs");
    expect(calls.join("\n")).toContain("npm run docs");
    it.marks("D", 0);
    expect(launch.runOf(it)!.is).toBe("done");
    it.marks("A");
    await starts("docs");
    expect(terminals.all).toEqual([it]);
    expect(launch.runOf(it)!.is).toBe("running");
  });

  it("open their page once, beside the tabs that are there", async () => {
    const { launch, calls, prints, starts, at, leaves } = session();
    await launch.read();
    await starts("dev");
    prints("Local: \x1b[36mhttp://localhost:\x1b[1m51");
    prints("73\x1b[22m/\x1b[0m\n");
    await vi.advanceTimersByTimeAsync(200);
    expect(calls).toContain('scripts.try {"address":"http://localhost:5173/"}');
    expect([at.panelTab, leaves.map((it) => it.address)]).toEqual(["Browser", ["https://getservo.dev/", "http://localhost:5173/"]]);
    at.panelTab = "Terminal";
    prints("http://localhost:9999/ too");
    await vi.advanceTimersByTimeAsync(200);
    launch.page("package.json dev");
    expect(leaves).toHaveLength(2);
    expect(calls.filter((it) => it.startsWith("page"))).toHaveLength(2);
  });

  it("wait for a server that is slow, and leave somebody alone who went on to something else", async () => {
    const { launch, calls, prints, starts, at, answers } = session();
    await launch.read();
    const it = await starts("dev");
    answers.answers = false;
    prints("http://127.0.0.1:3000");
    await vi.advanceTimersByTimeAsync(2_000);
    expect(launch.runOf(it)!.address).toBeNull();
    at.panelTab = "Files";
    answers.answers = true;
    await vi.advanceTimersByTimeAsync(5_000);
    expect([launch.runOf(it)!.address, at.panelTab]).toEqual(["http://127.0.0.1:3000", "Files"]);
    expect(calls.some((it) => it.startsWith("page"))).toBe(false);
  });

  it("open the page in the owner's own browser where the app has none", async () => {
    const { launch, calls, prints, starts } = session({ hasBrowser: false });
    await launch.read();
    await starts("dev");
    prints("http://localhost:3000/");
    await vi.advanceTimersByTimeAsync(200);
    expect(calls).not.toContain("link http://localhost:3000/");
    launch.page("package.json dev");
    expect(calls).toContain("link http://localhost:3000/");
  });

  it("say that they failed, but not when the owner stopped them", async () => {
    const { launch, calls, starts } = session();
    await launch.read();
    const it = await starts("dev");
    it.marks("D", 2);
    expect([launch.runOf(it)!.is, launch.runOf(it)!.code]).toEqual(["failed", 2]);
    it.drawn = { last: "no such file" } as never;
    launch.asksWhy(launch.scripts.find((one) => one.name === "dev")!);
    expect(calls.slice(-2)).toEqual(["field Find out why “dev” fails, and fix it", "with no such file"]);
    it.marks("A");
    await starts("dev");
    launch.press();
    expect(calls.at(-1)).toBe("1: \x03");
    it.marks("D", 1);
    expect(launch.runs.size).toBe(0);
  });

  it("do not run any more when they were stopped before their shell was ready", async () => {
    const { launch, terminals, calls, named } = session();
    await launch.read();
    launch.start(named("dev"));
    launch.stop("package.json dev");
    await terminals.shown!.begin(80, 24);
    terminals.shown!.marks("D", 0);
    terminals.shown!.pastes(true);
    await vi.advanceTimersByTimeAsync(5_000);
    expect(calls.join("\n")).not.toContain("npm run dev");
    expect(launch.runs.size).toBe(0);
  });

  it("take the same tab after a stop, but none where something waits at the prompt", async () => {
    const { launch, terminals, starts } = session();
    await launch.read();
    const it = await starts("dev");
    launch.press();
    it.marks("D", 130);
    it.marks("A");
    expect(await starts("dev")).toBe(it);
    it.marks("D", 0);
    terminals.puts("rm -r a\nrm -r b");
    it.pastes(true);
    expect(await starts("dev")).not.toBe(it);
    terminals.shown!.marks("D", 0);
    terminals.shown!.typed();
    await starts("dev");
    expect(terminals.all).toHaveLength(3);
  });

  it("go on through several lines, and end when the shell can't read them", async () => {
    const { launch, starts, terminals, calls, named } = session();
    await launch.read();
    const it = await starts("dev");
    it.marks("C");
    it.marks("C");
    expect(launch.runOf(it)!.is).toBe("running");
    it.marks("D", 0);
    it.pastes(true);
    launch.start(named("dev"));
    expect(calls.at(-1)).toContain("npm run dev");
    expect(launch.runOf(it)!.is).toBe("starting");
    it.marks("D", 2);
    expect(launch.runOf(it)!.is).toBe("failed");
    it.pastes(true);
    launch.start(named("dev"));
    launch.stop("package.json dev");
    expect([calls.at(-1), terminals.all.length, launch.runs.size]).toEqual(["1: \x03", 1, 0]);
  });

  it("have their page also when they print a lot", async () => {
    const { launch, calls, prints, starts } = session();
    await launch.read();
    await starts("dev");
    prints(`http://localhost:5173/\n${"GET /\n".repeat(1_000)}`);
    for (let n = 0; n < 10; n += 1) {
      prints("GET /\n");
      await vi.advanceTimersByTimeAsync(50);
    }
    expect(calls).toContain('scripts.try {"address":"http://localhost:5173/"}');
  });

  it("are not those of the folder before once the session moved", async () => {
    const { launch, at } = session();
    await launch.read();
    at.cwd = "/other";
    at.branches.read = async () => { throw new Error("gone"); };
    await launch.read();
    expect([launch.scripts, launch.folder]).toEqual([[], "/other"]);
  });

  it("are left once the owner closes their tab or runs something else in it", async () => {
    const { launch, starts, terminals } = session();
    await launch.read();
    const it = await starts("dev");
    it.marks("D", 0);
    it.marks("A");
    it.marks("C");
    expect(launch.runs.size).toBe(0);
    it.marks("D", 0);
    it.marks("A");
    await starts("dev");
    terminals.drop(terminals.shown!);
    expect(launch.runs.size).toBe(0);
  });
});

describe("a script that is added here", () => {
  it("is kept on this computer, and keeps its pin under a new name", async () => {
    const { launch, launcher, named, calls } = session();
    await launch.read();
    await launch.keeps({ ...fresh(), name: " Reset ", command: "dropdb x " }, null);
    launch.pin("own Reset");
    await expect(launch.keeps({ ...fresh(), name: "Reset", command: "y" }, null)).rejects.toThrow("There is a script called Reset already");
    await launch.keeps({ ...named("Reset"), name: "Wipe" }, named("Reset"));
    expect(launcher.of("/work")).toEqual({ own: [{ name: "Wipe", command: "dropdb x" }], pins: ["own Wipe"] });
    await launch.drops(named("Wipe"));
    expect(launcher.of("/work")).toEqual({ own: [], pins: [] });
    expect(calls).toEqual([]);
  });

  it("goes into the project when it is for everyone, and back", async () => {
    const { launch, launcher, named, calls } = session();
    await launch.read();
    await launch.keeps({ ...fresh(), name: "Reset", command: "x" }, null);
    await launch.keeps({ ...named("Reset"), isShared: true }, named("Reset"));
    expect(calls).toEqual(['scripts.set {"root":"/tree","was":null,"script":{"name":"Reset","command":"x"}}']);
    expect(launcher.of("/work").own).toEqual([]);
    await launch.keeps({ ...named("Seed"), isShared: false }, named("Seed"));
    expect(calls.at(-1)).toBe('scripts.set {"root":"/tree","was":"Seed","script":null}');
    expect(launcher.of("/work").own).toEqual([{ name: "Seed", command: "make seed" }]);
  });
});

describe("another app", () => {
  it("is chosen first, and then opens the worktree or the project at once", async () => {
    const { launch, launcher, calls } = session();
    await launch.read();
    await launch.opensIn();
    expect(launch.open).toBe("apps");
    launcher.opens(zed, launch.folder);
    launch.inTree(false);
    await launch.opensIn();
    expect(calls).toEqual(["/Applications/Zed.app /tree", "/Applications/Zed.app /work"]);
  });

  it("can be added", async () => {
    const { launcher, kept } = session();
    await launcher.look();
    await launcher.adds("/work");
    await launcher.adds("/work");
    expect(launcher.apps).toEqual([zed, nova]);
    expect(kept.at(-1)).toEqual({ app: nova.path, apps: [nova.path] });
  });
});

describe("the address of a server", () => {
  it("is found in what it prints", () => {
    const found = {
      "  ➜  Local:   \x1b[36mhttp://localhost:\x1b[1m5173\x1b[22m/\x1b[39m": "http://localhost:5173/",
      "Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...": "http://localhost:8000/",
      "Listening on http://[::]:8080.": "http://localhost:8080",
      "ready at https://[::1]:8443/docs?x=1, press q": "https://[::1]:8443/docs?x=1",
      "\x1b]8;;http://localhost:1/\x07here\x1b]8;;\x07 http://127.0.0.1:4000": "http://127.0.0.1:4000",
    };
    for (const [said, address] of Object.entries(found)) expect(addressIn(said), said).toBe(address);
  });
  it("is none that is elsewhere", () => {
    for (const said of ["see https://example.com/", "http://localhost.example.com/", "http://localhost:3000@example.com/", "localhost is up"]) expect(addressIn(said), said).toBeNull();
  });
  it("is said in short", () => expect(spokenAddress("http://localhost:5173/")).toBe("localhost:5173"));
});
