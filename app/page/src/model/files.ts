import type * as Servo from "servo-protocol";
import type { Branches } from "./branches";
import { Diff, type Picked, languageOf } from "./diff";
import { bytesOf } from "./pictures";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { type Node, inOrder } from "./tree";

/** What stands beside the tree. */
export type Content =
  | { is: "text"; diff: Diff; text: string }
  | { is: "picture"; url: string }
  | { is: "words"; text: string }
  | { is: "failed"; problem: Problem };

interface Folder {
  entries: Servo.FileEntry[];
  /** Whether there are more than are listed here. */
  hasMore: boolean;
}

/** How many of its files a folder shows, which is far more than anybody looks through. */
const ENTRIES_MOST = 4000;
/** How many folders in a folder are read with it, to know which of them share a line with the one inside. */
const AHEAD_MOST = 60;
/** Servo watches this many files and folders. */
const WATCHED_MOST = 200;

export const isMarkdown = (path: string) => /\.(md|mdx|markdown)$/i.test(path);
const join = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);

/** The files of the folder that a session works in, as the side panel shows them. It only reads. */
export class Files extends Store {
  /** The top of the tree, once that is known. */
  root: string | null = null;
  problem: Problem | null = null;
  path: string | null = null;
  content: Content | null = null;
  /** The file that `content` is of, while the chosen one is still read. */
  contentPath: string | null = null;
  picked: Picked | null = null;
  /** Whether each Markdown file is shown as its source, where the owner said so. */
  readonly asSource = new Map<string, boolean>();

  private folders = new Map<string, Folder>();
  private open = new Set<string>();
  private isWatched = false;
  private isStale = true;
  /** A file to show once the folder is read. */
  private wanted: string | null = null;
  private reading = 0;
  private contentOf = 0;
  private hash: string | null = null;
  private watched = "";

  constructor(private readonly server: () => Server, private readonly branches: Branches) {
    super();
  }

  /** Read and hear of changes for as long as somebody looks. */
  watch() {
    this.isWatched = true;
    if (this.isStale) void this.read();
    else this.hear();
    return () => {
      this.isWatched = false;
      this.hear();
    };
  }

  /** They may be others now, also all of them, as after another branch. */
  touch() {
    this.isStale = true;
    if (this.isWatched) void this.read();
  }

  private async read() {
    const mine = (this.reading += 1);
    this.isStale = false;
    const place = await this.branches.read();
    if (mine !== this.reading) return;
    if (!place) {
      this.problem = this.branches.problem;
      // It is read once Servo is back.
      if (!this.problem) this.isStale = true;
      return this.changed();
    }
    const isOther = place.root !== this.root;
    if (isOther) {
      this.root = place.root;
      this.folders.clear();
      this.open.clear();
      this.forget();
    }
    if (this.wanted !== null) {
      const { wanted } = this;
      this.wanted = null;
      const names = wanted.split("/");
      names.slice(0, -1).forEach((_, at) => this.open.add(names.slice(0, at + 1).join("/")));
      if (this.path !== wanted) {
        this.path = wanted;
        this.picked = null;
        this.hash = null;
      }
    }
    try {
      const wanted = ["", ...this.open];
      const before = this.folders;
      const next = new Map<string, Folder>();
      await Promise.all(wanted.map((path) =>
        this.load(path, next).catch((error: unknown) => {
          if (path === "") throw error;
          this.open.delete(path);
        })));
      if (mine !== this.reading) return;
      // What was read ahead stays until it is read again.
      this.folders = new Map([...before, ...next]);
      this.problem = null;
      if (this.path === null) this.path = this.first();
    } catch (error) {
      if (mine !== this.reading) return;
      const problem = Problem.of(error);
      if (problem.code === "gone") this.isStale = true;
      else this.problem = problem;
    }
    this.changed();
    this.hear();
    if (this.path) await this.show();
  }

  private forget() {
    this.path = null;
    this.content = null;
    this.contentPath = null;
    this.picked = null;
    this.hash = null;
  }

  /** A file to begin with: what the project says of itself, or else its first one. */
  private first(): string | null {
    const files = (this.folders.get("")?.entries ?? []).filter((it) => it.kind === "file" && !it.denied && !it.ignored);
    const name = (files.find((it) => /^readme(\.|$)/i.test(it.name)) ?? files.find((it) => !it.name.startsWith(".")))?.name;
    return name ?? null;
  }

  private async list(path: string): Promise<Folder> {
    const entries: Servo.FileEntry[] = [];
    let page: Servo.FileList;
    do {
      page = await this.server().ask("files.list", { root: this.root!, path, after: entries.at(-1)?.name ?? null });
      entries.push(...page.entries);
    } while (page.more && page.entries.length && entries.length < ENTRIES_MOST);
    return { entries, hasMore: !!page.more };
  }

  /** Read a folder into `folders`, and as far into those in it as they hold only one folder. */
  private async load(path: string, folders: Map<string, Folder>): Promise<void> {
    const own = await this.list(path);
    folders.set(path, own);
    const inside = own.entries.filter((it) => it.kind === "folder" && !it.ignored && !it.denied).slice(0, AHEAD_MOST);
    await Promise.all(inside.map(async (it) => {
      for (let at: string | null = join(path, it.name); at !== null; ) {
        const next: Folder | null = await this.list(at).catch(() => null);
        if (!next) return;
        folders.set(at, next);
        const only: Servo.FileEntry | null = onlyFolder(next);
        at = only ? join(at, only.name) : null;
      }
    }));
  }

  get isRead() {
    return this.folders.has("");
  }

  /** The rows of the tree. A folder that holds only one folder shares its row. */
  get nodes(): Node[] {
    const rows: Node[] = [];
    const walk = (folder: string, depth: number) => {
      const own = this.folders.get(folder);
      for (const it of inOrder(own?.entries ?? [])) {
        let path = join(folder, it.name);
        const isDim = !!it.ignored || !!it.denied;
        if (it.kind !== "folder" || it.denied) {
          const shut = it.denied ? "Servo keeps this from being read"
            : it.kind === "link" ? "A link, which is not followed" : it.kind !== "file" ? "Nothing that can be read" : undefined;
          rows.push({ kind: "file", path, name: it.name, depth, isDim, ...(shut ? { shut } : {}) });
          continue;
        }
        let name = it.name;
        for (let only = onlyFolder(this.folders.get(path)); only; only = onlyFolder(this.folders.get(path))) {
          name += `/${only.name}`;
          path = join(path, only.name);
        }
        const isShut = !this.open.has(path);
        rows.push({ kind: "folder", path, name, depth, isShut, isDim });
        if (!isShut) walk(path, depth + 1);
      }
      if (own?.hasMore) rows.push({ kind: "file", path: join(folder, "…"), name: "More files are not shown", depth, isDim: true, shut: "" });
    };
    walk("", 0);
    return rows;
  }

  async fold(folder: string) {
    if (this.open.delete(folder)) {
      this.changed();
      return this.hear();
    }
    try {
      // It opens with what is in it, so that no row comes later than the others.
      const next = new Map<string, Folder>();
      await this.load(folder, next);
      for (const [path, it] of next) this.folders.set(path, it);
      this.open.add(folder);
    } catch (error) {
      this.content = { is: "failed", problem: Problem.of(error) };
      this.contentPath = this.path;
    }
    this.changed();
    this.hear();
  }

  /** Show the file at `path`, with the folders around it open. */
  reveal(path: string) {
    this.wanted = path;
    this.touch();
  }

  choose(path: string) {
    if (path === this.path) return;
    this.path = path;
    this.picked = null;
    this.hash = null;
    this.changed();
    this.hear();
    void this.show();
  }

  /** Show a Markdown file as its source, or as what that says. */
  showAs(path: string, isSource: boolean) {
    this.asSource.set(path, isSource);
    this.picked = null;
    this.changed();
  }

  pick(picked: Picked | null) {
    this.picked = picked;
    this.changed();
  }

  /** Read the chosen file. What is the same as before stays, with the lines that are picked. */
  private async show() {
    const mine = (this.contentOf += 1);
    const { path, root } = this;
    if (path === null || root === null) return;
    let next: Content;
    let hash: string | null = null;
    try {
      const it = await this.server().ask("files.read", { root, path });
      hash = it.sha256 ?? null;
      if (mine !== this.contentOf || (hash !== null && hash === this.hash)) return;
      next = contentOf(it, path);
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.contentOf || problem.code === "gone") return;
      next = { is: "failed", problem };
    }
    const old = this.content;
    this.content = next;
    this.contentPath = path;
    this.hash = hash;
    // The picked lines are others now.
    this.picked = null;
    this.changed();
    if (old?.is === "picture") setTimeout(() => URL.revokeObjectURL(old.url), 1000);
  }

  /** Have Servo say when what is shown changes. It watches for one window at a time. */
  private hear() {
    const paths = this.isWatched && this.root && this.isRead ? [...(this.path ? [this.path] : []), "", ...this.open].slice(0, WATCHED_MOST) : [];
    const said = JSON.stringify([this.root, paths]);
    if (said === this.watched || (!paths.length && !this.watched)) return;
    this.watched = paths.length ? said : "";
    this.server().call("files.watch", { root: this.root!, paths }, () => {});
  }

  /** Another Servo runs now, which watches nothing. */
  wasLost() {
    this.watched = "";
    this.isStale = true;
  }

  hears({ root, paths }: Servo.FilesChanged) {
    if (root !== this.root || !this.isWatched) return;
    if (paths.some((it) => it === "" || this.open.has(it))) void this.read();
    else if (this.path && paths.includes(this.path)) void this.show();
  }
}

const onlyFolder = (it: Folder | undefined): Servo.FileEntry | null => {
  const [only, other] = it?.entries ?? [];
  return only && !other && only.kind === "folder" && !only.denied && !only.ignored ? only : null;
};

function contentOf(it: Servo.FileContent, path: string): Content {
  switch (it.kind) {
    case "text":
      return it.text ? { is: "text", text: it.text, diff: Diff.whole(it.text, languageOf(path)) } : { is: "words", text: "This file is empty." };
    case "picture":
      return { is: "picture", url: URL.createObjectURL(new Blob([bytesOf(it.data_b64 ?? "")], { type: it.media_type ?? "" })) };
    case "large": return { is: "words", text: "This file is too large to show here." };
    default: return { is: "words", text: "This file has no lines to show." };
  }
}
