import type * as Servo from "servo-protocol";
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import type { Branches } from "../src/model/branches";
import type { Conversation } from "../src/model/conversation";
import { Files, type KeptTabs, type Open, Shown, type TabStore, apart, leadOf, linked, titleAt } from "../src/model/files";
import { Named } from "../src/model/named";
import { Problem, type Server } from "../src/model/server";
import { type Reply, SERVO, World, linesOf, until } from "./world";

/** A project by its paths. What ends with `!` is ignored by git, and with `?` kept from being read. */
const world = (paths: string[], store: TabStore | null = null) => {
  const at = { root: "/w", paths, texts: {} as Record<string, string>, asked: [] as string[], watched: [] as string[], lists: null as ((path: string) => object[]) | null };
  const ask = async (method: string, params: { path: string; paths: string[] }) => {
    if (method === "files.read") {
      at.asked.push(params.path);
      const text = at.texts[params.path] ?? params.path;
      return { bytes: 1, kind: "text", text, sha256: text } satisfies Servo.FileContent;
    }
    if (at.lists) return { entries: at.lists(params.path) } as Servo.FileList;
    const top = params.path ? `${params.path}/` : "";
    const entries = new Map<string, Servo.FileEntry>();
    for (const it of at.paths) {
      const path = it.replace(/[!?]$/, "");
      if (!path.startsWith(top)) continue;
      const [name, ...rest] = path.slice(top.length).split("/");
      entries.set(name!, { name: name!, kind: rest.length ? "folder" : "file", ignored: it.endsWith("!"), denied: it.endsWith("?") });
    }
    if (!entries.size) throw new Problem("there is no such folder", undefined, "not_found");
    return { entries: [...entries.values()] } satisfies Servo.FileList;
  };
  const server = { ask, call: (_: string, params: { paths: string[] }) => (at.watched = params.paths) } as unknown as Server;
  const branches = { problem: null, read: async () => ({ root: at.root }) } as unknown as Branches;
  return { at, server, it: new Files(() => server, branches, undefined, undefined, store) };
};
const rows = (it: Files, withIgnored = true) => it.nodes(withIgnored).map((one) => `${" ".repeat(one.depth)}${one.name}${one.kind === "folder" ? "/" : ""}${one.isDim ? " dim" : ""}`);

describe("the files of a project", () => {
  test("begin shut, with what the project says of itself", async () => {
    const { at, it } = world(["src/ui/deep/a.ts", "src/ui/deep/b.ts", "target/x!", ".env?", "Cargo.toml", "README.md"]);
    it.watch();
    await until("a file is there", () => it.content !== null);
    expect(rows(it)).toEqual(["src/", "target/ dim", ".env dim", "Cargo.toml", "README.md"]);
    expect(it.path).toBe("README.md");
    expect(at.watched).toEqual(["README.md", ""]);
    await it.fold("src");
    await it.fold("src/ui");
    expect(rows(it).slice(0, 4)).toEqual(["src/", " ui/", "  deep/", "target/ dim"]);
    expect(at.watched).toEqual(["README.md", "", "src", "src/ui"]);
    await it.fold("src");
    expect(at.watched).toEqual(["README.md", "", "src/ui"]);
  });

  test("are without what Git ignores until the owner wants it, but for a folder that a message names", async () => {
    const { at, it } = world([]);
    const file = (name: string, ignored = false) => ({ name, kind: "file", ignored });
    at.lists = (path) => (path === "logs" ? [file("one.log", true)]
      : [{ name: "build", kind: "folder", ignored: true }, { name: "logs", kind: "folder" }, { name: "src", kind: "folder" }, file("a.log", true), file("b.ts")]);
    it.watch();
    await until("they are read", () => it.content !== null);
    // A folder with nothing else in it isn't ignored itself.
    await it.fold("logs");
    const own = ["logs/", " Only gitignored files dim", "src/", "b.ts"];
    expect(rows(it, false)).toEqual(own);
    expect(rows(it)).toEqual(["build/ dim", "logs/", " one.log dim", "src/", "a.log dim", "b.ts"]);
    // One that is open keeps its tab.
    it.choose("a.log");
    expect([rows(it, false), it.path]).toEqual([own, "a.log"]);
  });

  test("have an ignored folder that a message names, with what is in it", async () => {
    const { at, it } = world(["src/a.ts"]);
    const list = (path: string) => (path === "dist" ? [{ name: "js", kind: "folder", ignored: true }] : path === "dist/js" ? [{ name: "x.js", kind: "file", ignored: true }]
      : [{ name: "dist", kind: "folder", ignored: true }, { name: "other", kind: "folder", ignored: true }, { name: "a.ts", kind: "file" }]);
    at.lists = list;
    it.watch();
    await until("they are read", () => it.content !== null);
    expect(rows(it, false)).toEqual(["a.ts"]);
    it.goTo("/w/dist/js", null, true);
    await until("it is there", () => it.nodes(false).length > 1);
    expect(rows(it, false)).toEqual(["dist/ dim", " js/ dim", "  x.js dim", "a.ts"]);
  });

  test("have the tabs of before the start, without those whose files are gone, and read only the one in front", async () => {
    const files = [["gone/a.ts", true], ["b.ts", true], ["src/gone.ts", true], ["src/c.ts", true], ["/etc/hosts", true], ["d.ts", false]].map(([path, isKept]) => ({ path, isKept }) as Open);
    let kept: KeptTabs | null = { root: "/w", files, at: "src/gone.ts" };
    const store = { read: () => kept, write: (it: KeptTabs) => (kept = it) };
    const first = world(["b.ts", "src/c.ts", "d.ts", "README.md"], store);
    first.it.watch();
    await until("the one in front is there", () => first.it.content !== null);
    const all = (it: Files) => it.tabs.map((one) => `${one.path}${one.isKept ? "" : "?"}${one.path === it.path ? " <" : ""}`);
    expect(all(first.it)).toEqual(["b.ts", "src/c.ts <", "/etc/hosts", "d.ts?"]);
    expect(first.at.asked).toEqual(["src/c.ts"]);
    // What is chosen takes the place of the last one, and is there the next time.
    first.it.choose("README.md");
    first.it.close("src/c.ts");
    const next = world(["b.ts", "README.md"], store);
    next.it.watch();
    await until("they are there", () => next.it.content !== null);
    expect(all(next.it)).toEqual(["b.ts", "/etc/hosts", "README.md? <"]);
    // With all of them closed, none comes by itself.
    for (const { path } of next.it.tabs) next.it.close(path);
    const last = world(["b.ts", "README.md"], store);
    last.it.watch();
    await until("the tree is there", () => last.it.isRead);
    expect([last.it.tabs, last.it.path]).toEqual([[], null]);
    // In another folder they say nothing.
    kept = { root: "/other", files, at: "b.ts" };
    const other = world(["b.ts", "README.md"], store);
    other.it.watch();
    await until("a file is there", () => other.it.content !== null);
    expect(all(other.it)).toEqual(["README.md? <"]);
  });

  test("are found by name, and what was found before stays until the next is there", async () => {
    const asked: [string, boolean][] = [];
    const waiting: ((it: Servo.FoundFiles) => void)[] = [];
    const it = new Named((text, withIgnored) => {
      asked.push([text, withIgnored]);
      return new Promise((done) => waiting.push(done));
    });
    it.look("l", false);
    expect(it.isOn).toBe(false);
    it.look("li", false);
    waiting[1]!({ paths: ["src/limit.rs", "lib.rs"] });
    waiting[0]!({ paths: ["late"] });
    await until("they are there", () => it.isOn);
    expect([it.found.map((one) => one.path), it.path]).toEqual([["src/limit.rs", "lib.rs"], "src/limit.rs"]);
    it.move(1);
    it.move(1);
    expect(it.path).toBe("lib.rs");
    it.look("li ", false);
    expect(asked).toHaveLength(2);
    it.look("li", true);
    expect([asked.at(-1), it.path]).toEqual([["li", true], "lib.rs"]);
    waiting[2]!({ paths: ["lib.rs", "out/li.js"], ignored: ["out/li.js"] });
    await until("the others are there", () => it.found[1]?.isDim === true);
    it.look("", true);
    expect(it.isOn).toBe(false);
  });

  test("are without what Git keeps for itself, which is a file in a worktree", async () => {
    const { it } = world([".git/HEAD", ".github/ci.yml", ".gitignore", "a.ts", "vendor/.git", "vendor/b.ts"]);
    it.watch();
    await until("they are read", () => it.content !== null);
    await it.fold("vendor");
    expect(rows(it)).toEqual([".github/", "vendor/", " b.ts", ".gitignore", "a.ts"]);
  });

  test("show what is in a folder that is opened while they are read again", async () => {
    const { it, server } = world(["src/a.ts", "README.md"]);
    it.watch();
    await until("a file is there", () => it.content !== null);
    const { ask } = server;
    // What comes first: what is in the folder, or the project that is read again.
    for (const isFolderFirst of [true, false]) {
      const [first, last] = [Promise.withResolvers<void>(), Promise.withResolvers<void>()];
      const slow = async (method: string, params: { path: string; paths: string[] }) => {
        const isFolder = params.path === "src";
        const answer = await ask(method, params);
        await (isFolder === isFolderFirst ? first : last).promise;
        return answer;
      };
      server.ask = slow as unknown as typeof ask;
      it.hears({ root: "/w", paths: [""] });
      await new Promise((done) => setTimeout(done, 5));
      const opened = it.fold("src");
      first.resolve();
      await new Promise((done) => setTimeout(done, 5));
      last.resolve();
      await opened;
      await new Promise((done) => setTimeout(done, 5));
      expect(rows(it), isFolderFirst ? "the folder first" : "the project first").toEqual(["src/", " a.ts", "README.md"]);
      server.ask = ask;
      await it.fold("src");
    }
  });

  test("are read again when Servo says so, and only what is different", async () => {
    const { at, it } = world(["a.ts", "b.ts"]);
    const leave = it.watch();
    await until("a file is there", () => it.content !== null);
    it.pick({ a: 0, b: 0, side: null });
    it.hears({ root: "/w", paths: ["a.ts"] });
    await until("it is read again", () => at.asked.length === 2);
    await new Promise((done) => setTimeout(done, 5));
    // The same text keeps the lines that are picked.
    expect(it.picked).not.toBeNull();
    at.texts["a.ts"] = "other";
    it.hears({ root: "/other", paths: ["a.ts"] });
    expect(at.asked).toHaveLength(2);
    it.hears({ root: "/w", paths: ["a.ts"] });
    await until("it has the new text", () => it.content?.is === "text" && it.content.text === "other");
    expect(it.picked).toBeNull();
    at.paths.push("c.ts");
    it.hears({ root: "/w", paths: [""] });
    await until("the new file is there", () => it.nodes().length === 3);
    leave();
    expect(at.watched).toEqual([]);
    it.touch();
    await new Promise((done) => setTimeout(done, 5));
    expect(at.asked).toHaveLength(4);
  });

  test("are others when the session works in another folder", async () => {
    const { at, it } = world(["src/a.ts", "a.ts"]);
    it.watch();
    await until("they are read", () => it.isRead);
    await it.fold("src");
    Object.assign(at, { root: "/v", paths: ["src/b.ts", "b.ts"] });
    it.touch();
    await until("the other root is there", () => it.root === "/v" && it.path === "b.ts");
    expect(rows(it)).toEqual(["src/", "b.ts"]);
  });

  test("show the file that was asked for, with its folders open", async () => {
    const { it } = world(["a.ts", "src/ui/b.ts", "src/c.ts"]);
    it.reveal("src/ui/b.ts");
    it.watch();
    await until("it is there", () => it.contentPath === "src/ui/b.ts");
    expect(rows(it)).toEqual(["src/", " ui/", "  b.ts", " c.ts", "a.ts"]);
    it.reveal("a.ts");
    await until("the other one is there", () => it.contentPath === "a.ts");
  });

  test("are open in tabs, and the next one takes over the tab that nobody kept", async () => {
    const { at, it } = world(["a.ts", "b.ts", "c.ts", "src/d.ts"]);
    const tabs = () => it.tabs.map((one) => `${one.path}${it.isKept(one) ? "" : "?"}${one.path === it.path ? " <" : ""}`);
    it.watch();
    await until("a file is there", () => it.content !== null);
    it.choose("b.ts");
    expect(tabs()).toEqual(["b.ts? <"]);
    it.keep("b.ts");
    it.choose("a.ts");
    it.reveal("src/d.ts");
    await until("the other one is there", () => it.contentPath === "src/d.ts");
    expect(tabs()).toEqual(["b.ts", "src/d.ts? <"]);
    it.keep("src/d.ts");
    it.choose("b.ts");
    it.choose("c.ts");
    expect(tabs()).toEqual(["b.ts", "src/d.ts", "c.ts? <"]);
    it.choose("src/d.ts");
    it.close("b.ts");
    expect(tabs()).toEqual(["src/d.ts <", "c.ts?"]);
    it.close("src/d.ts");
    expect(tabs()).toEqual(["c.ts? <"]);
    it.close("c.ts");
    expect([it.path, it.content]).toEqual([null, null]);
    // Nothing opens by itself after that.
    const asked = at.asked.length;
    it.touch();
    await new Promise((done) => setTimeout(done, 5));
    expect([it.path, at.asked.length]).toEqual([null, asked]);
  });

  test("with one name are told apart by the shortest part of their folders", () => {
    expect(apart(["a/x/index.ts", "b/x/index.ts", "main.ts"])).toEqual(["a/x", "b/x", ""]);
    expect(apart(["src/index.ts", "src/routes/index.ts", "index.ts"])).toEqual(["src", "routes", "/"]);
  });

  test("have the pictures of a Markdown file from the project alone", async () => {
    const links = ["b.png", "./b.png?raw=true", "../c%20d.png#x", "/top.svg", "../../../etc/x.png", "https://x.y/b.png", "//x.y/b.png", "data:image/png;base64,AA", "file:///etc/x.png", "#gh-dark-mode-only", "%"];
    expect(links.map((it) => linked("docs/a/README.md", it))).toEqual(
      ["docs/a/b.png", "docs/a/b.png", "docs/c d.png", "top.svg", null, null, null, null, null, null, "docs/a/%"]);
    const asked: string[] = [];
    const shown = new Shown("docs/README.md", async (path) => {
      asked.push(path);
      if (path === "docs/gone.png") throw new Error("there is no such file");
      return path.endsWith(".png") ? { bytes: 1, kind: "picture", media_type: "image/png", data_b64: "AA==" } : { bytes: 1, kind: "text", text: "<svg/>" };
    });
    const found = await Promise.all(["a.png", "a.png", "b.svg", "c.html", "gone.png", "https://x.y/z.png"].map((it) => shown.of(it)));
    expect(found.map((it) => !!it)).toEqual([true, true, true, false, false, false]);
    expect(asked).toEqual(["docs/a.png", "docs/b.svg", "docs/c.html", "docs/gone.png"]);
    shown.forget();
  });

  test("hold a folder that went away", async () => {
    const { at, it } = world(["src/a.ts", "a.ts"]);
    it.watch();
    await until("they are read", () => it.isRead);
    await it.fold("src");
    at.paths = ["a.ts"];
    it.hears({ root: "/w", paths: [""] });
    await until("it is gone", () => it.nodes().length === 1);
    expect(it.problem).toBeNull();
  });
});

/** Against a real `servo rpc`, in a Git repository. */
describe.skipIf(!SERVO)("a session in a repository", { timeout: 60_000 }, () => {
  const inRepository = (replies: Reply[], run: (world: World, git: (...args: string[]) => string) => Promise<void>) =>
    World.with(replies, "all", async (world) => {
      const git = (...args: string[]) =>
        execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", ...args], {
          cwd: world.project, encoding: "utf8", stdio: ["ignore", "pipe", "ignore"],
          env: { ...process.env, GIT_CONFIG_GLOBAL: "/dev/null", GIT_CONFIG_NOSYSTEM: "1" },
        }).trim();
      git("init", "-b", "main");
      writeFileSync(join(world.project, "README.md"), "# Work\n\nOne.\n");
      git("add", ".");
      git("commit", "-m", "start");
      await run(world, git);
    });
  const work = async (it: Conversation, text: string) => {
    const ends = () => linesOf(it).filter((line) => line === "end: completed").length;
    const before = ends();
    it.write(text);
    it.send();
    await until("Servo asks, or goes on", () => it.stage.is === "needs" || it.stage.is === "open");
    if (it.stage.is === "needs") {
      const { need } = it.stage as { need: Servo.NeedTrust };
      it.again({ trust: { accept: true, digest: need.digest } });
    }
    await until("the turn ends", () => ends() > before, 15_000);
  };
  const begin = async (world: World) => {
    const desk = await world.desk();
    const it = desk.newConversation(await desk.add(world.project));
    desk.shows(it);
    await it.branches.read(true);
    return it;
  };

  test("shows its files before it begins, and hears of new ones", () =>
    inRepository([], async (world) => {
      const it = await begin(world);
      expect(it.panelTab).toBe("Files");
      const leave = it.files.watch();
      await until("a file is there", () => it.files.content?.is === "text");
      expect(it.files.path).toBe("README.md");
      writeFileSync(join(world.project, "new.txt"), "new\n");
      await until("the new file is there", () => it.files.nodes().some((one) => one.path === "new.txt"));
      leave();
      expect(it.isNew).toBe(true);
    }));

  test("goes to another branch, and says why it does not", () =>
    inRepository([{ run: ["touch began; while [ ! -e go ]; do sleep 0.02; done; rm began go"] }, { text: "Hello." }, { text: "Hello again." }], async (world, git) => {
      git("branch", "other");
      const it = await begin(world);
      expect(it.branchLabel).toBe("main");
      expect(it.branches.now?.branches?.map((one) => one.name)).toEqual(["other"]);
      const done = work(it, "Hello");
      await until("it works", () => existsSync(join(world.project, "began")), 15_000);
      await it.chooseBranch("other");
      expect(it.notice?.message).toContain("is at work in");
      expect(git("branch", "--show-current")).toBe("main");
      writeFileSync(join(world.project, "go"), "");
      await done;
      // It is done as soon as it says so.
      await it.chooseBranch("other");
      expect(git("branch", "--show-current")).toBe("other");
      expect(it.branchLabel).toBe("other");
      // The next turn is shorter, and its end is told before Servo has let go of it.
      await work(it, "Hello again");
      it.say(null);
      await it.chooseBranch("main");
      expect([it.notice, git("branch", "--show-current")]).toEqual([null, "main"]);
      await it.chooseBranch("mine", true);
      expect(git("branch", "--show-current")).toBe("mine");
      writeFileSync(join(world.project, "README.md"), "other\n");
      await it.chooseBranch("main");
      expect(git("branch", "--show-current")).toBe("mine");
      expect(it.branchLabel).toBe("mine");
      expect(it.notice?.message).toBeTruthy();
    }));

  test("begins in a new worktree, from the branch that was chosen", () =>
    inRepository([{ run: ["cat which.txt > got.txt"] }, { text: "Done." }], async (world, git) => {
      git("checkout", "-b", "other");
      writeFileSync(join(world.project, "which.txt"), "other\n");
      git("add", ".");
      git("commit", "-m", "other");
      git("checkout", "main");
      const it = await begin(world);
      it.toggleWorktree();
      expect(it.branchLabel).toBe("New worktree from main");
      await it.chooseBranch("other");
      expect(it.branchLabel).toBe("New worktree from other");
      expect(git("branch", "--show-current")).toBe("main");
      await work(it, "Which is it?");
      await until("it knows where it is", () => it.cwd !== world.project);
      expect(readFileSync(join(it.cwd, "got.txt"), "utf8")).toBe("other\n");
      expect(existsSync(join(world.project, "got.txt"))).toBe(false);
      await until("its branch is known", () => it.branches.now?.linked === true);
      expect(it.canMove).toBe(false);
    }));

  test("moves to a worktree with what is not committed, and goes on there", () =>
    inRepository([{ text: "Hello." }, { run: ["cat README.md > got.txt"] }, { text: "Done." }], async (world, git) => {
      const it = await begin(world);
      await work(it, "Hello");
      writeFileSync(join(world.project, "README.md"), "mine\n");
      expect(it.canMove).toBe(true);
      await it.moveToWorktree();
      expect(it.notice?.code).toBe("done");
      expect(it.cwd).not.toBe(world.project);
      await work(it, "Go on");
      expect(readFileSync(join(it.cwd, "got.txt"), "utf8")).toBe("mine\n");
      expect(git("branch", "--show-current")).toBe("main");
      expect(it.branchLabel).toBe(it.branches.now?.current);
      expect(it.canMove).toBe(false);
    }));
});

describe("a link in a Markdown file", () => {
  test("leads to a file, a folder, a part, or lines", () => {
    const to = (link: string) => {
      const it = leadOf("docs/guide.md", link);
      return it && [it.path, it.isFolder, it.part, it.lines];
    };
    expect(["other.md", "../src/", "..%2Fa%20b.md#L3-L9", "../src/a.rs#L7", "x.md#the-part", "#here", "?plain=1#here", "#%C3%BC"].map(to)).toEqual([
      ["docs/other.md", false, null, null], ["src", true, null, null], ["a b.md", false, null, [3, 9]], ["src/a.rs", false, null, [7, 7]],
      ["docs/x.md", false, "the-part", null], ["docs/guide.md", false, "here", null], ["docs/guide.md", false, "here", null], ["docs/guide.md", false, "\u00fc", null],
    ]);
    for (const it of ["https://a.b", "mailto:a@b.c", "javascript:x()", "//a.b/c", "../../out.md", "#", ""]) expect(to(it), it).toBeNull();
  });
  test("names a title the way that GitHub does", () => {
    const titles = ["Where it lives", "The `memory` command", "What's new?", "Setup", "Setup", "\u00dcber_uns - 1.2"];
    expect(["where-it-lives", "the-memory-command", "whats-new", "setup", "setup-1", "\u00fcber_uns---12", "none"].map((it) => titleAt(titles.map((one) => one.replaceAll("`", "")), it))).toEqual([0, 1, 2, 3, 4, 5, -1]);
    expect(["foo", "foo-1", "foo-2"].map((it) => titleAt(["Foo", "Foo 1", "Foo"], it))).toEqual([0, 1, 2]);
  });
  test("is followed, and the file with the link keeps its tab", async () => {
    const { it } = world(["README.md", "docs/a.md", "docs/LICENSE", "docs/deep.1/b.md"]);
    it.asSource.set("docs/a.md", true);
    it.watch();
    await until("a file shows", () => it.content !== null);
    const go = (link: string) => it.follow(it.path!, leadOf(it.path!, link)!);
    await go("docs/a.md#part");
    await until("the file shows", () => it.contentPath === "docs/a.md");
    expect(it.toPart).toEqual({ path: "docs/a.md", part: "part" });
    expect(it.tabs.map((one) => one.path)).toEqual(["README.md", "docs/a.md"]);
    expect(it.asSource.get("docs/a.md")).toBe(false);
    await go("deep.1");
    await until("the folder opens", () => rows(it).some((row) => row.trim() === "b.md"));
    expect(it.path).toBe("docs/a.md");
    await go("LICENSE");
    await until("the file without an ending shows", () => it.contentPath === "docs/LICENSE");
    expect(it.toPart).toBeNull();
  });
});
