import type * as Servo from "servo-protocol";
import type { Branches } from "./branches";
import type { Picked } from "./diff";
import { type Edit, Edits } from "./edits";
import { bytesOf } from "./pictures";
import { destination } from "./rich";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { type Node, inOrder } from "./tree";

/** What stands beside the tree. */
export type Content =
  | { is: "text"; edit: Edit; text: string }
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
/** Servo watches this many files and folders. */
const WATCHED_MOST = 200;

export const isMarkdown = (path: string) => /\.(md|mdx|markdown)$/i.test(path);
const join = (folder: string, name: string) => (folder ? `${folder}/${name}` : name);

/** The file of the project that `link` in the file at `from` is, or `null` for an address and what is outside of it. */
export function linked(from: string, link: string): string | null {
  let path = link.replace(/[?#].*$/s, "");
  if (!path || path.startsWith("//") || /^[a-z][a-z\d+.-]*:/i.test(path) || destination(link)) return null;
  try {
    path = decodeURIComponent(path);
  } catch {
    // It is a name with a percent sign in it.
  }
  const names = path.startsWith("/") ? [] : from.split("/").slice(0, -1);
  for (const name of path.split("/")) {
    if (name === "..") {
      if (names.pop() === undefined) return null;
    } else if (name && name !== ".") names.push(name);
  }
  return names.join("/") || null;
}

/** The pictures of the project that a Markdown file shows, each read once. None comes from the network. */
export class Shown {
  private readonly known = new Map<string, Promise<string | null>>();

  constructor(private readonly path: string, private readonly read: (path: string) => Promise<Servo.FileContent>) {}

  /** Where the page finds what `link` names, or nothing when that is no picture of the project. */
  of(link: string): Promise<string | null> {
    const path = linked(this.path, link);
    if (!path) return Promise.resolve(null);
    let found = this.known.get(path);
    if (!found) this.known.set(path, (found = this.read(path).then((it) => pictureOf(it, path), () => null)));
    return found;
  }

  forget() {
    for (const it of this.known.values()) void it.then((url) => url && URL.revokeObjectURL(url));
    this.known.clear();
  }
}

/** An SVG is text to Servo. As a picture, the page runs and loads nothing of it. */
function pictureOf(it: Servo.FileContent, path: string): string | null {
  const [data, type] = it.kind === "picture" ? [bytesOf(it.data_b64 ?? ""), it.media_type ?? ""]
    : it.kind === "text" && /\.svg$/i.test(path) ? [it.text ?? "", "image/svg+xml"] : [null, ""];
  return data === null ? null : URL.createObjectURL(new Blob([data], { type }));
}

/** The files of the folder that a session works in, as the side panel shows them and the owner edits them. */
export class Files extends Store {
  /** The top of the tree, once that is known. */
  root: string | null = null;
  problem: Problem | null = null;
  path: string | null = null;
  content: Content | null = null;
  /** The file that `content` is of, while the chosen one is still read. */
  contentPath: string | null = null;
  picked: Picked | null = null;
  /** The pictures in a Markdown file. */
  pictures: Shown | null = null;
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

  constructor(
    private readonly server: () => Server, private readonly branches: Branches, readonly edits = new Edits(server),
    /** Whether Servo can be who changes a file now. */
    private readonly isAtWork = () => false,
  ) {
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
      const next = new Map<string, Folder>();
      await Promise.all(wanted.map((path) =>
        this.list(path).then((it) => next.set(path, it), (error: unknown) => {
          if (path === "") throw error;
          this.open.delete(path);
        })));
      if (mine !== this.reading) return;
      this.folders = next;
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
    this.leave();
    this.path = null;
    this.content = null;
    this.contentPath = null;
    this.picked = null;
    this.hash = null;
  }

  private leave() {
    const { content } = this;
    // The editor is gone a moment later.
    if (content?.is === "text") setTimeout(() => this.content !== content && this.edits.leave(content.edit.root, content.edit.path), 1000);
  }

  /** Take what the disk has in the place of unsaved text. */
  useTheirs() {
    if (this.content?.is !== "text") return;
    const { edit } = this.content;
    if (edit.theirs?.text != null) return edit.useTheirs();
    this.edits.drop(edit);
    this.hash = null;
    void this.show();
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

  get isRead() {
    return this.folders.has("");
  }

  /** The rows of the tree. */
  get nodes(): Node[] {
    const rows: Node[] = [];
    const walk = (folder: string, depth: number) => {
      const own = this.folders.get(folder);
      for (const it of inOrder(own?.entries ?? [])) {
        const path = join(folder, it.name);
        const isDim = !!it.ignored || !!it.denied;
        if (it.kind !== "folder" || it.denied) {
          const shut = it.denied ? "Servo keeps this from being read"
            : it.kind === "link" ? "A link, which is not followed" : it.kind !== "file" ? "Nothing that can be read" : undefined;
          rows.push({ kind: "file", path, name: it.name, depth, isDim, ...(shut ? { shut } : {}) });
          continue;
        }
        const isShut = !this.open.has(path);
        rows.push({ kind: "folder", path, name: it.name, depth, isShut, isDim });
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
      this.folders.set(folder, await this.list(folder));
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
  private async show(): Promise<void> {
    const mine = (this.contentOf += 1);
    const { path, root } = this;
    if (path === null || root === null) return;
    let next: Content;
    let hash: string | null = null;
    const steps = this.edits.of(root, path)?.steps;
    try {
      const it = await this.server().ask("files.read", { root, path });
      hash = it.sha256 ?? null;
      if (mine !== this.contentOf) return;
      // What was read can be older than what was saved meanwhile.
      if (steps !== undefined && this.edits.of(root, path)?.steps !== steps) return this.show();
      if (hash !== null && hash === this.hash && (this.content?.is !== "text" || this.content.edit.hash === hash)) return;
      next = it.kind === "text" ? { is: "text", text: it.text ?? "", edit: this.edits.read(root, path, it.text ?? "", hash, this.isAtWork()) } : contentOf(it);
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.contentOf || problem.code === "gone") return;
      const edit = problem.code === "not_found" ? this.edits.gone(root, path, this.isAtWork()) : null;
      next = edit ? { is: "text", text: "", edit } : { is: "failed", problem };
    }
    if (this.contentPath !== path) this.leave();
    if (next.is === "text") next.edit.isAtWork = this.isAtWork;
    const old = this.content;
    this.content = next;
    this.contentPath = path;
    this.hash = hash;
    const oldPictures = this.pictures;
    this.pictures = isMarkdown(path) ? new Shown(path, (one) => this.server().ask("files.read", { root, path: one })) : null;
    // The picked lines are others now.
    this.picked = null;
    this.changed();
    setTimeout(() => {
      if (old?.is === "picture") URL.revokeObjectURL(old.url);
      oldPictures?.forget();
    }, 1000);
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

function contentOf(it: Servo.FileContent): Content {
  switch (it.kind) {
    case "picture":
      return { is: "picture", url: URL.createObjectURL(new Blob([bytesOf(it.data_b64 ?? "")], { type: it.media_type ?? "" })) };
    case "large": return { is: "words", text: "This file is too large to show here." };
    default: return { is: "words", text: "This file has no lines to show." };
  }
}
