import type { KeptCanvases } from "./canvases";
import type * as Servo from "servo-protocol";
import type { Branches } from "./branches";
import { Diff, type Picked, languageOf } from "./diff";
import { type Bytes, held, opened } from "./bytes";
import { type Edit, Edits } from "./edits";
import { type FileKind, codeOf, kindOfBytes, kindOfText } from "./kinds";
import { bytesOf } from "./pictures";
import { destination } from "./rich";
import { isSecret } from "./secrets";
import { Problem, type Server } from "./server";
import { soonOr } from "./soon";
import { Store } from "./store";
import { Named } from "./named";
import { type Node, inOrder } from "./tree";

/** What stands beside the tree. */
export type Content =
  | { is: "text"; edit: Edit; text: string }
  /** One that is lent is in use elsewhere too. */
  | { is: "picture"; url: string; isLent?: boolean }
  /** A text from outside of the project, to read. */
  | { is: "lines"; diff: Diff; text?: string }
  /** What is no text, as what it is. */
  | { is: "bytes"; kind: FileKind; bytes: Bytes }
  | { is: "words"; text: string }
  | { is: "failed"; problem: Problem };

/** How far a view is scrolled, and how high what is in it was then. */
export interface Spot {
  top: number;
  left: number;
  height: number;
}

/** A whole path without `.` and `..` in it. */
export function plainPath(path: string): string {
  const names: string[] = [];
  for (const name of path.split("/")) {
    if (name === "..") names.pop();
    else if (name && name !== ".") names.push(name);
  }
  return `/${names.join("/")}`;
}

/** The tabs of a session as the app keeps them, so that they are there after its next start. */
export interface KeptTabs {
  root: string;
  files: Open[];
  /** The one that was shown. */
  at: string | null;
}
/** What the side panel of a session had open. */
export interface KeptPanel {
  files?: KeptTabs;
  canvases?: KeptCanvases;
}
/** Where they are kept. */
export interface TabStore {
  read(): KeptTabs | null;
  write(it: KeptTabs): void;
}

/** What is not in the project: a file elsewhere, by its whole path, or something that only a message has. */
export const isElsewhere = (path: string) => path.startsWith("/");
const HELD = "//";
/** Whether it has no place on the disk. */
export const isHeld = (path: string) => path.startsWith(HELD);

const newSpot = (): Spot => ({ top: 0, left: 0, height: 0 });

/** A file that is open. */
export interface Open {
  path: string;
  /** Otherwise the next file takes its place. */
  isKept: boolean;
}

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
/** The shortest part of its folder that tells each of `paths` from the others with the same name, and nothing where the name does. */
export function apart(paths: string[]): string[] {
  const all = paths.map((path) => path.split("/"));
  return all.map((own) => {
    const folder = own.slice(0, -1);
    const twins = all.filter((it) => it !== own && it.at(-1) === own.at(-1)).map((it) => it.slice(0, -1));
    if (!twins.length) return "";
    const end = (it: string[], n: number) => it.slice(-n).join("/");
    let n = 1;
    while (n < folder.length && twins.some((it) => end(it, n) === end(folder, n))) n += 1;
    return end(folder, n) || "/";
  });
}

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

/** What a link in a Markdown file leads to: a file or folder of the project, a part of one, or lines of it. */
export interface Lead {
  path: string;
  /** Whether the link itself says that it is one. */
  isFolder: boolean;
  /** The title that it names, as GitHub writes that in an address. */
  part: string | null;
  lines: [first: number, last: number] | null;
}

export function leadOf(from: string, link: string): Lead | null {
  const [, own, , hash = ""] = /^([^?#]*)(\?[^#]*)?(?:#(.*))?$/s.exec(link) ?? [];
  const path = own ? linked(from, own) : hash ? from : null;
  if (!path) return null;
  const lines = /^L(\d{1,7})(?:C\d+)?(?:-L?(\d{1,7})(?:C\d+)?)?$/.exec(hash);
  const first = lines ? Math.max(1, Number(lines[1])) : 0;
  return {
    path, isFolder: !!own && /(?:^|\/)(?:\.{1,2})?$/.test(own), part: lines || !hash ? null : decodedOf(hash),
    lines: lines ? [first, Math.max(first, Number(lines[2] ?? first))] : null,
  };
}
function decodedOf(text: string): string {
  try {
    return decodeURIComponent(text);
  } catch {
    return text;
  }
}

/** Which of `titles` the address part `part` names, or -1. GitHub makes the parts from the titles this way. */
export function titleAt(titles: string[], part: string): number {
  const seen = new Map<string, number>();
  return titles.map((it) => {
    const own = it.trim().toLowerCase().replace(/[^\p{L}\p{M}\p{N}\p{Pc}\- ]/gu, "").replaceAll(" ", "-");
    let name = own;
    while (seen.has(name)) {
      seen.set(own, seen.get(own)! + 1);
      name = `${own}-${seen.get(own)}`;
    }
    seen.set(name, 0);
    return name;
  }).indexOf(part.toLowerCase());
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
  /** The files that are open, in the order of their tabs. */
  tabs: Open[] = [];
  /** The one of them that is shown. */
  path: string | null = null;
  content: Content | null = null;
  /** The file that `content` is of, while the chosen one is still read. */
  contentPath: string | null = null;
  picked: Picked | null = null;
  /** The pictures in a Markdown file. */
  pictures: Shown | null = null;
  /** Whether a file that can show as more than its lines is shown as its source, where the owner said so. */
  readonly asSource = new Map<string, boolean>();

  /** Where the view of each open file was left. */
  private spots = new Map<string, [text: Spot, formatted: Spot]>();
  /** Whether a file to begin with was looked for. */
  private hasBegun = false;

  private folders = new Map<string, Folder>();
  private open = new Set<string>();
  private isWatched = false;
  private isStale = true;
  /** What to show once the folder is read. */
  private wanted: { path: string; lines?: [first: number, last: number] | null; isFolder?: boolean } | null = null;
  /** The lines of a file that a message names, for the editor to show once. */
  hit: { path: string; lines: [first: number, last: number]; isShown: boolean } | null = null;
  /** The title that a link names, for the formatted file to show once. */
  toPart: { path: string; part: string } | null = null;
  /** The row that the tree brings into view. */
  toRow: { path: string; isFolder: boolean } | null = null;
  /** The folder that a message named last. It is shown also where Git ignores it. */
  private named: string | null = null;
  /** When a message or a search last brought a file up. */
  shownAt = 0;
  /** The search for one by its name. */
  readonly search = new Named((text, ignored) => this.server().ask("files.find", { root: this.root!, text, by_name: true, ignored }));
  /** What messages have that is on no disk, by the paths that stand for it here. */
  private readonly held = new Map<string, { id: object | string; read: () => Promise<Content> }>();
  private lastHeld = 0;
  /** Tabs from before the start whose files may be gone. */
  private unsure = new Set<string>();
  private reading = 0;
  private contentOf = 0;
  private hash: string | null = null;
  private watched = "";
  /** The folders that were read again since Servo watches them. */
  private heardOf = "";

  constructor(
    private readonly server: () => Server, private readonly branches: Branches, readonly edits = new Edits(server),
    /** Whether Servo can be who changes a file now. */
    private readonly isAtWork = () => false,
    private readonly store: TabStore | null = null,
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

  /** Read them once before somebody looks, so that they are there then. */
  ahead() {
    if (this.isStale && !this.isWatched) void this.read();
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
      this.problem = this.isWatched ? this.branches.problem : null;
      // It is read once Servo is back, or somebody looks.
      if (!this.problem) this.isStale = true;
      return this.changed();
    }
    const isOther = place.root !== this.root;
    if (isOther) {
      const kept = this.root === null ? this.store?.read() : null;
      this.root = place.root;
      this.folders.clear();
      this.open.clear();
      this.forget();
      if (kept?.root === this.root) this.restore(kept);
    }
    if (this.wanted) this.find(this.wanted);
    try {
      const wanted = ["", ...this.open];
      const next = new Map<string, Folder>();
      await Promise.all(wanted.map((path) =>
        this.list(path).then((it) => next.set(path, it), (error: unknown) => {
          if (path === "") throw error;
          this.open.delete(path);
        })));
      const gone = await this.gone(next);
      if (mine !== this.reading) return;
      // One that was opened since is in what was there.
      for (const path of this.open) {
        const own = this.folders.get(path);
        if (own && !next.has(path)) next.set(path, own);
      }
      this.folders = next;
      this.problem = null;
      if (gone.size) this.without(gone);
      this.unsure.clear();
      const first = this.hasBegun || this.path !== null ? null : this.first();
      this.hasBegun = true;
      if (first !== null) this.turnTo(first);
      this.keepTabs();
    } catch (error) {
      if (mine !== this.reading) return;
      const problem = Problem.of(error);
      // Who looks later sees what is then, and not why it could not be read ahead.
      if (problem.code === "gone" || !this.isWatched) this.isStale = true;
      else this.problem = problem;
    }
    this.changed();
    this.hear();
    if (this.path) await this.show();
  }

  private find({ path: whole, lines, isFolder = false }: NonNullable<Files["wanted"]>) {
    this.wanted = null;
    const path = whole.startsWith(`${this.root}/`) ? whole.slice(this.root!.length + 1) : whole;
    if (!isElsewhere(path)) {
      const names = path.split("/");
      (isFolder ? names : names.slice(0, -1)).forEach((_, at) => this.open.add(names.slice(0, at + 1).join("/")));
      this.toRow = { path, isFolder };
      if (isFolder) this.named = path;
    }
    if (isFolder) return;
    if (this.path !== path) this.turnTo(path);
    if (!lines) return;
    this.hit = { path, lines, isShown: false };
    // Only the source has them.
    this.asSource.set(path, true);
    if (this.contentPath === path) this.keepsHidden(path, this.content);
  }

  /** The tabs are there at once, and each file is read when it is shown. */
  private restore({ files, at }: KeptTabs) {
    this.tabs = files;
    this.unsure = new Set(files.map((it) => it.path).filter((it) => !isElsewhere(it) && !this.edits.isStuck(this.root, it)));
    this.path = files.some((it) => it.path === at) ? at : null;
    // The owner closed all of them.
    this.hasBegun = !files.length;
  }
  /** Which of the unsure files are gone, as their folders say. `known` are those that were just read. */
  private async gone(known: ReadonlyMap<string, Folder>): Promise<Set<string>> {
    const above = (path: string) => path.slice(0, Math.max(0, path.lastIndexOf("/")));
    const folders = new Map(known);
    await Promise.all([...new Set([...this.unsure].map(above))].filter((it) => !folders.has(it)).map((path) =>
      this.list(path).then((it) => folders.set(path, it), (error: unknown) => {
        if (Problem.of(error).code === "not_found") folders.set(path, { entries: [], hasMore: false });
      })));
    return new Set([...this.unsure].filter((path) => {
      const folder = folders.get(above(path));
      return !!folder && !folder.hasMore && !folder.entries.some((it) => join(above(path), it.name) === path && it.kind === "file");
    }));
  }
  /** Take the tabs of `gone` away. The next one that is left takes the place of the one that was shown. */
  private without(gone: ReadonlySet<string>) {
    const at = this.tabs.findIndex((it) => it.path === this.path);
    const isLeft = (it: Open) => !gone.has(it.path);
    const next = [...this.tabs.slice(Math.max(0, at)), ...this.tabs.slice(0, Math.max(0, at)).reverse()].find(isLeft);
    this.tabs = this.tabs.filter(isLeft);
    if (this.path !== null && gone.has(this.path)) this.turnTo(next?.path ?? null);
  }
  /** Have the app keep them. What only a message has is on no disk, so it can't come back. */
  keepTabs() {
    if (this.root === null || !this.hasBegun) return;
    const files = this.tabs.filter((it) => !isHeld(it.path)).map((it) => ({ path: it.path, isKept: this.isKept(it) }));
    this.store?.write({ root: this.root, files, at: this.path !== null && isHeld(this.path) ? null : this.path });
  }

  private forget() {
    this.named = null;
    this.search.look("", false);
    const { tabs } = this;
    this.tabs = [];
    for (const it of tabs) this.leave(it.path);
    this.turnTo(null);
    this.hasBegun = false;
  }

  /** The file at `path` has no tab any more. Text that is not saved stays, and is there when it is opened again. */
  private leave(path: string) {
    const { root } = this;
    this.spots.delete(path);
    this.held.delete(path);
    // The editor is gone a moment later.
    if (root !== null) setTimeout(() => (this.root !== root || !this.tabs.some((it) => it.path === path)) && this.edits.leave(root, path), 1000);
  }

  /** Show the file at `path`, in a tab of its own or in that of the last one that is not kept. */
  private turnTo(path: string | null) {
    if (path !== null && !this.tabs.some((it) => it.path === path)) {
      const next = { path, isKept: false };
      const loose = this.tabs.find((it) => !this.isKept(it));
      this.tabs = loose ? this.tabs.map((it) => (it === loose ? next : it)) : [...this.tabs, next];
      if (loose) this.leave(loose.path);
    }
    this.path = path;
    if (this.toPart?.path !== path) this.toPart = null;
    this.picked = null;
    this.hash = null;
    if (path !== null) return;
    this.contentOf += 1;
    this.content = this.contentPath = null;
  }

  /** Whether SQLite keeps changes of the database at `path` in a file beside it, which is only read once SQLite joins them. */
  hasLog(path: string) {
    const [folder, name] = [path.slice(0, Math.max(0, path.lastIndexOf("/"))), path.slice(path.lastIndexOf("/") + 1)];
    return !!this.folders.get(folder)?.entries.some((it) => it.name === `${name}-wal`);
  }

  /** What waits for the owner keeps its tab, too. */
  isKept = (it: Open) => it.isKept || this.edits.isStuck(this.root, it.path);

  /** Let no other file take the tab of this one. */
  keep(path: string) {
    if (!this.tabs.some((it) => it.path === path && !it.isKept)) return;
    this.tabs = this.tabs.map((it) => (it.path === path ? { path, isKept: true } : it));
    this.keepTabs();
    this.changed();
  }

  /** Close the tab, and show the next one when it was in view. */
  close(path: string) {
    const at = this.tabs.findIndex((it) => it.path === path);
    if (at < 0) return;
    this.tabs = this.tabs.filter((it) => it.path !== path);
    this.leave(path);
    const isShown = this.path === path;
    if (isShown) this.turnTo((this.tabs[at] ?? this.tabs[at - 1])?.path ?? null);
    this.keepTabs();
    if (!isShown) return this.changed();
    this.changed();
    this.hear();
    void this.show();
  }

  /** Where the view of the file was left, which it writes itself. */
  spotOf(path: string, isDoc: boolean): Spot {
    let both = this.spots.get(path);
    if (!both) this.spots.set(path, (both = [newSpot(), newSpot()]));
    return both[isDoc ? 1 : 0];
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
    // Git's own folder is nothing to look into. In a worktree and a submodule it is a file.
    return { entries: entries.filter((it) => it.name !== ".git"), hasMore: !!page.more };
  }

  get isRead() {
    return this.folders.has("");
  }

  /**
   * The rows of the tree. What Git ignores is among them with `withIgnored`, and without it only a folder that a
   * message named, and the way to it.
   */
  nodes(withIgnored = true): Node[] {
    const rows: Node[] = [];
    const { named } = this;
    const isShown = (path: string) => named !== null && (path === named || path.startsWith(`${named}/`) || named.startsWith(`${path}/`));
    const walk = (folder: string, depth: number) => {
      const own = this.folders.get(folder);
      if (!own && folder) rows.push({ kind: "coming", path: join(folder, "…"), name: "Reading the folder", depth, isDim: true });
      const all = inOrder(own?.entries ?? []);
      const entries = withIgnored ? all : all.filter((it) => !it.ignored || isShown(join(folder, it.name)));
      for (const it of entries) {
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
      if (own?.hasMore) rows.push({ kind: "note", path: join(folder, "…"), name: "More files are not shown", depth, isDim: true });
      else if (all.length && !entries.length) rows.push({ kind: "note", path: join(folder, "…"), name: "Only gitignored files", depth, isDim: true });
    };
    walk("", 0);
    return rows;
  }

  async fold(folder: string) {
    if (this.open.delete(folder)) {
      this.changed();
      return this.hear();
    }
    const listed = this.list(folder);
    // It opens with what is in it, so that no row comes later than the others, or else with a sign that it is read.
    await soonOr(listed.then(() => {}));
    this.open.add(folder);
    if (!this.folders.has(folder)) this.changed();
    try {
      const own = await listed;
      // Only now, because all of them can have been read again since.
      this.folders.set(folder, own);
    } catch (error) {
      this.open.delete(folder);
      this.content = { is: "failed", problem: Problem.of(error) };
      this.contentPath = this.path;
    }
    this.changed();
    this.hear();
  }

  /** What is selected in the editor. */
  get selected(): string {
    const state = this.content?.is === "text" ? this.content.edit.state : null;
    return state ? state.sliceDoc(state.selection.main.from, state.selection.main.to).trim() : "";
  }

  /** Show the file at `path`, with the folders around it open. */
  reveal(path: string) {
    this.shownAt = performance.now();
    this.wanted = { path };
    this.touch();
  }

  /** Show what a message names, by its whole path. A folder opens in the tree. */
  goTo(path: string, lines: [number, number] | null, isFolder: boolean) {
    this.shownAt = performance.now();
    this.wanted = { path, lines, isFolder };
    this.touch();
  }

  /** Go where a link in the file at `from` leads. That file keeps its tab, so there is a way back. */
  async follow(from: string, { path, part, lines, isFolder }: Lead) {
    this.toPart = part === null ? null : { path, part };
    // Only the formatted file has titles.
    if (part !== null && isMarkdown(path)) this.asSource.set(path, false);
    if (path === from && !lines) return this.changed();
    this.keep(from);
    const { root } = this;
    if (root === null) return;
    const at = path.lastIndexOf("/");
    const above = path.slice(0, Math.max(0, at));
    // Only the folder around it knows whether it is one. When that takes long, it opens as a file, which most links name.
    let around = this.folders.get(above);
    if (!isFolder && !around) await soonOr(this.list(above).then((it) => void (around = it), () => {}));
    if (this.root !== root || this.path !== from) return;
    this.goTo(`${root}/${path}`, lines, isFolder || around?.entries.find((it) => it.name === path.slice(at + 1))?.kind === "folder");
  }

  /** Show something that has no path. The same `id` is the same thing. */
  hold(name: string, id: object | string, read: () => Promise<Content>) {
    let path = [...this.held].find(([, it]) => it.id === id)?.[0];
    if (!path) this.held.set((path = `${HELD}${(this.lastHeld += 1)}/${name}`), { id, read });
    this.shownAt = performance.now();
    this.wanted = { path };
    this.touch();
  }

  choose(path: string) {
    if (path === this.path) return;
    this.turnTo(path);
    this.keepTabs();
    this.changed();
    this.hear();
    void this.show();
  }

  /** Show a file as its source, or as what that says. */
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
    if (isElsewhere(path)) return this.showOther(root, path, mine);
    let next: Content | null;
    let hash: string | null = null;
    const steps = this.edits.of(root, path)?.steps;
    try {
      const it = await this.server().ask("files.read", { root, path });
      hash = it.sha256 ?? null;
      if (mine !== this.contentOf) return;
      // What was read can be older than what was saved meanwhile.
      if (steps !== undefined && this.edits.of(root, path)?.steps !== steps) return this.show();
      if (hash !== null && hash === this.hash && (this.content?.is !== "text" || this.content.edit.hash === hash)) return;
      const text = it.kind === "text" ? it.text ?? "" : null;
      // A PDF can be made of letters alone.
      next = text?.startsWith("%PDF-") ? { is: "bytes", kind: "pdf", bytes: held(new TextEncoder().encode(text)) }
        : text !== null ? { is: "text", text, edit: this.edits.read(root, path, text, hash, this.isAtWork()) } : contentOf(it, path);
      if (!next) {
        const bytes = await opened(this.server(), root, path);
        const head = await bytes.read(0, 512);
        if (mine !== this.contentOf || bytes.version === this.hash) return;
        hash = bytes.version;
        next = { is: "bytes", kind: seenAs(path, head), bytes };
      }
    } catch (error) {
      const problem = Problem.of(error);
      if (mine !== this.contentOf || problem.code === "gone") return;
      const edit = problem.code === "not_found" ? this.edits.gone(root, path, this.isAtWork()) : null;
      next = edit ? { is: "text", text: "", edit } : { is: "failed", problem };
    }
    if (next.is === "text") next.edit.isAtWork = this.isAtWork;
    this.put(path, next, hash);
  }

  /** What is elsewhere is read when it is opened, and only to look at. */
  private async showOther(root: string, path: string, mine: number) {
    if (this.contentPath === path && this.content?.is !== "failed") return;
    let next: Content;
    try {
      const held = this.held.get(path);
      if (held) next = await held.read();
      else {
        const { content } = await this.server().ask("files.attach", { folder: root, path });
        next = content.kind === "text" ? { is: "lines", diff: Diff.whole(content.text ?? "", languageOf(path)), text: content.text ?? "" } : contentOf(content, path) ?? { is: "words", text: content.kind === "large" ? "This file is too large to show here." : "This file has no lines to show." };
      }
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "gone") return;
      next = { is: "failed", problem };
    }
    if (mine === this.contentOf) this.put(path, next, null);
  }

  /** Values stay hidden, also when a message or a search names a line beside them. */
  private keepsHidden(path: string, it: Content | null) {
    const text = it?.is === "text" ? it.edit.text : it?.is === "lines" ? it.text : undefined;
    if (this.hit?.path === path && !this.hit.isShown && text !== undefined && isSecret(text, codeOf(path) ?? "")) this.asSource.delete(path);
  }

  private put(path: string, next: Content, hash: string | null) {
    this.keepsHidden(path, next);
    const { root, content: old } = this;
    this.content = next;
    this.contentPath = path;
    this.hash = hash;
    const oldPictures = this.pictures;
    this.pictures = isMarkdown(path) && !isElsewhere(path) ? new Shown(path, (one) => this.server().ask("files.read", { root: root!, path: one })) : null;
    // The picked lines are others now.
    this.picked = null;
    this.changed();
    setTimeout(() => {
      if (old?.is === "picture" && !old.isLent) URL.revokeObjectURL(old.url);
      oldPictures?.forget();
    }, 1000);
  }

  /** Have Servo say when what is shown changes. It watches for one window at a time. */
  private hear() {
    const paths = this.isWatched && this.root && this.isRead ? [...(this.path && !isElsewhere(this.path) ? [this.path] : []), "", ...this.open].slice(0, WATCHED_MOST) : [];
    const said = JSON.stringify([this.root, paths]);
    if (said === this.watched || (!paths.length && !this.watched)) return;
    this.watched = paths.length ? said : "";
    const folders = JSON.stringify([this.root, ["", ...this.open]]);
    const isOther = paths.length > 0 && folders !== this.heardOf;
    if (isOther || !paths.length) this.heardOf = paths.length ? folders : "";
    this.server().call("files.watch", { root: this.root!, paths }, () => {
      // Nobody is told of what came into a folder after it was read and before Servo watched it.
      if (isOther && folders === this.heardOf) void this.read();
    });
  }

  /** Another Servo runs now, which watches nothing. */
  wasLost() {
    this.watched = "";
    this.heardOf = "";
    this.isStale = true;
  }

  hears({ root, paths }: Servo.FilesChanged) {
    if (root !== this.root || !this.isWatched) return;
    if (paths.some((it) => it === "" || this.open.has(it))) {
      void this.read();
      this.search.again();
    }
    else if (this.path && paths.includes(this.path)) void this.show();
  }
}

/** What came whole. Nothing when it has to be read in parts. */
function contentOf(it: Servo.FileContent, path: string): Content | null {
  if (it.data_b64 == null) return null;
  const all = bytesOf(it.data_b64);
  return { is: "bytes", kind: seenAs(path, all), bytes: held(all) };
}
/** A text that is too large to edit can still be a table. */
const seenAs = (path: string, head: Uint8Array): FileKind => (kindOfText(path) === "table" && !head.subarray(0, 512).includes(0) ? "table" : kindOfBytes(path, head));
