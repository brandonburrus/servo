import type * as Servo from "servo-protocol";
import { Diff, type Picked, languageOf } from "./diff";
import { type Bytes, before } from "./bytes";
import { codeOf } from "./kinds";
import { isSecret, linesFrom, withoutValues } from "./secrets";
import { spelled } from "./seen";
import { Problem, type Server } from "./server";
import { Store } from "./store";
import { firstOf } from "./tree";
import type { Asks } from "./undo";
import { ago } from "./words";

/** Reading them runs git, so what comes close together is read once. */
const REST = 400;

const sameView = (a: Servo.ChangeView, b: Servo.ChangeView) => JSON.stringify(a) === JSON.stringify(b);
/** One that is in no list, and there all the same. */
const isApart = (it: Servo.ChangeView) => it.kind === "agent" || it.kind === "commit";
const SESSION: Servo.ChangeView = { kind: "session" };

/** Whether no command of the session changed a file: the owner or another program did. False also when nobody can tell. */
export const isOthers = (it: Servo.ChangedFile) => !!it.causes?.length && it.causes.every((one) => !one.label);

const since = (at: number) => {
  const it = ago(at);
  return it === "now" ? "just now" : `${it} ago`;
};

/** Who changed a file and when, by the last command that did. Null when nobody can tell. */
export function changedBy(causes: Servo.ChangeCause[] | null | undefined): { text: string; at_ms: number | null; call?: string | null } | null {
  if (!causes) return null;
  const last = causes.at(-1);
  if (!last) return { text: "Changed before this session", at_ms: null };
  const command = causes.findLast((it) => it.label);
  if (!command) return { text: `Changed by you or another program, ${since(last.at_ms)}`, at_ms: last.at_ms };
  const text = `Changed by “${spelled(command.label)}”, ${since(command.at_ms)}`;
  return { text: command === last ? text : `${text}, and after that by you or another program`, at_ms: command.at_ms, call: command.call ?? null };
}

/** What stands in the place of lines that can't be shown. */
export type Shown =
  /** `hidden` is the same without the values, of a file with keys in it. */
  | { is: "lines"; diff: Diff; hidden?: Diff }
  /** One that is no text can show as what it is. */
  | { is: "words"; text: string; isBinary?: boolean }
  | { is: "failed"; problem: Problem };

/** What a session changed, as the side panel shows it. */
export class Changes extends Store {
  views: Servo.ChangeView[] = [];
  view: Servo.ChangeView = SESSION;
  set: Servo.ChangeSet | null = null;
  problem: Problem | null = null;
  /** Whether it was read once. */
  isRead = false;
  path: string | null = null;
  /** A file that was asked for and is as it was, or has another name by now. */
  missing: string | null = null;
  private sought: string | null = null;
  picked: Picked | null = null;
  /** Folders that are folded. */
  shut: ReadonlySet<string> = new Set();

  private shown = new Map<string, Shown>();
  private asking = new Set<string>();
  /** The files that are shown whole. */
  private whole = new Set<string>();
  /** Whether somebody looks. What nobody looks at is not read. */
  private isWatched = false;
  private isStale = true;
  private wasChosen = false;
  private reading = 0;
  private isReading = false;
  private timer: ReturnType<typeof setTimeout> | null = null;
  private lastRead = -Infinity;

  constructor(private readonly asks: Asks) {
    super();
  }

  watch() {
    this.isWatched = true;
    // Nobody says when the owner or another program changes a file, so it is read again for each look.
    this.touch();
    return () => {
      this.isWatched = false;
    };
  }

  /** It compares something else now, such as the files of a session that just began. */
  starts() {
    this.reading += 1;
    this.isReading = this.isRead = this.wasChosen = false;
    this.view = SESSION;
    this.views = [];
    this.set = this.problem = this.path = this.missing = this.sought = this.picked = null;
    this.touch();
    this.changed();
  }

  /** Files may be others now. */
  touch() {
    this.isStale = true;
    if (this.isWatched) this.soon();
  }

  private soon() {
    this.timer ??= setTimeout(() => {
      this.timer = null;
      // In a large repository it takes a second, so it never runs twice at once for the same view.
      if (this.isWatched && !this.isReading) void this.read();
    }, Math.max(0, this.lastRead + REST - Date.now()));
  }

  private async read() {
    const mine = (this.reading += 1);
    this.isReading = true;
    this.isStale = false;
    let isGone = false;
    try {
      const { views } = await this.asks.ask("changes.views", {});
      if (mine !== this.reading) return;
      this.views = views;
      // Without checkpoints there is no view of the session. Some are in no list.
      if (!isApart(this.view) && !views.some((it) => sameView(it, this.view)))
        this.view = (this.wasChosen ? undefined : views.find((it) => it.kind === "uncommitted")) ?? views[0] ?? SESSION;
      const set = views.length || isApart(this.view) ? await this.asks.ask("changes", { view: this.view }) : null;
      if (mine !== this.reading) return;
      this.takes(set);
    } catch (error) {
      if (mine !== this.reading) return;
      const problem = Problem.of(error);
      // It is read again once the session is back.
      if (problem.code === "gone") this.isStale = isGone = true;
      else this.problem = problem;
    }
    this.isReading = false;
    this.isRead = this.isRead || !this.isStale;
    this.lastRead = Date.now();
    this.changed();
    // Something changed meanwhile. When the session is gone, its return says so.
    if (this.isStale && this.isWatched && !isGone) this.soon();
  }

  private takes(set: Servo.ChangeSet | null) {
    this.problem = null;
    this.set = set;
    const paths = set?.files.map((it) => it.path) ?? [];
    const { sought } = this;
    this.sought = null;
    if (sought || (this.missing && paths.includes(this.missing))) {
      const path = (sought ?? this.missing)!;
      this.missing = paths.includes(path) ? null : path;
      this.path = this.missing ? null : path;
      this.picked = null;
    } else if (!this.missing && (!this.path || !paths.includes(this.path))) {
      this.path = firstOf(paths);
      this.picked = null;
    }
    // What is the same as before keeps its lines, so that nothing flickers.
    const known = new Set(set?.files.map(this.keyOf));
    for (const key of this.shown.keys()) if (!known.has(key)) this.shown.delete(key);
    this.load();
  }

  private keyOf = (it: Servo.ChangedFile) =>
    JSON.stringify([this.view, it.path, it.status, it.content, it.renamed_from ?? null]);

  get file(): Servo.ChangedFile | null {
    return this.set?.files.find((it) => it.path === this.path) ?? null;
  }
  /** The lines of the chosen file, or null while they are read. */
  get lines(): Shown | null {
    return (this.file && this.shown.get(this.keyOf(this.file))) ?? null;
  }

  /** The lines of the file at `path` that are new or others, once they are read. */
  newLinesOf(path: string): ReadonlySet<number> | undefined {
    // The file can have other lines since a commit.
    if (this.view.kind === "commit") return undefined;
    const file = this.set?.files.find((it) => it.path === path);
    if (!file) return undefined;
    const shown = this.shown.get(this.keyOf(file));
    if (!shown) {
      this.load(file);
      return undefined;
    }
    if (shown.is !== "lines") return undefined;
    let known = this.newLines.get(shown);
    if (!known) this.newLines.set(shown, (known = new Set(shown.diff.lines.filter((it) => it.side === "after").map((it) => it.n))));
    return known;
  }
  private newLines = new WeakMap<Shown, Set<number>>();

  private load(file = this.file) {
    const { set } = this;
    if (!file || !set) return;
    const key = this.keyOf(file);
    if (this.shown.has(key) || this.asking.has(key)) return;
    this.asking.add(key);
    const { path } = file;
    void readLines(this.asks, set, file).then((it) => {
      this.asking.delete(key);
      // Who looks at the whole file goes on with that while it changes.
      if (it.is === "lines" && this.whole.has(path)) for (const one of [it.diff, it.hidden]) one?.showAll();
      // The selection counts lines, which are others now.
      if (this.file && this.keyOf(this.file) === key) this.picked = null;
      this.shown.set(key, it);
      this.changed();
    });
  }

  /** Show every line of the chosen file, or only those near its changes. */
  showWhole(isWhole: boolean) {
    if (!this.path || this.lines?.is !== "lines") return;
    if (isWhole) this.whole.add(this.path);
    else this.whole.delete(this.path);
    this.picked = null;
    for (const it of [this.lines.diff, this.lines.hidden]) {
      if (isWhole) it?.showAll();
      else it?.foldAll();
    }
    this.changed();
  }

  /** Names one state of `file`, which is another one once it has other bytes. */
  stateOf = (file: Servo.ChangedFile) => this.keyOf(file);
  /** All of `file` as it was before or is after, whatever it is. */
  contentOf(file: Servo.ChangedFile, side: Servo.ChangeSide): Promise<Bytes> {
    const set = { ...this.set!, files: [file] };
    return before((offset) => this.asks.ask("changes.content", { set, side, offset }));
  }

  choose(path: string) {
    if (path === this.path) return;
    this.path = path;
    this.missing = this.sought = null;
    this.picked = null;
    this.load();
    this.changed();
  }

  /** Show a file among all that the session changed, which says so when it is not there any more. */
  seek(path: string) {
    this.look(SESSION);
    if (this.set?.files.some((it) => it.path === path)) this.choose(path);
    this.sought = path;
    this.touch();
  }

  look(view: Servo.ChangeView) {
    this.wasChosen = true;
    if (sameView(view, this.view)) return;
    this.missing = null;
    this.view = view;
    this.picked = null;
    void this.read();
    this.changed();
  }

  pick(picked: Picked | null) {
    this.picked = picked;
    this.changed();
  }

  fold(folder: string) {
    const shut = new Set(this.shut);
    if (!shut.delete(folder)) shut.add(folder);
    this.shut = shut;
    this.changed();
  }

  /** Whether a command of the session changed a file, for the panel to open at the first one. */
  static async hasAny(asks: Asks): Promise<boolean> {
    try {
      const { files } = await asks.ask("changes", { view: SESSION });
      return files.some((it) => it.causes?.some((one) => one.call));
    } catch {
      // Without checkpoints nobody can tell.
      return false;
    }
  }
}

const UNCOMMITTED: Servo.ChangeView = { kind: "uncommitted" };

/** Answers for `Changes` where no session has begun: what is not committed in `folder`. Reading it starts none. */
export async function withoutSession(server: Pick<Server, "ask">, folder: string, method: string, params: object): Promise<unknown> {
  switch (method) {
    case "changes.views": return { views: [UNCOMMITTED] } satisfies Servo.ChangeViews;
    case "changes":
      try {
        return await server.ask("workspaces.changes", { folder });
      } catch (error) {
        // Without a repository or trust there is nothing to show yet, and nothing went wrong.
        if (["invalid", "untrusted"].includes(Problem.of(error).code ?? "")) return { about: "", files: [], view: UNCOMMITTED } satisfies Servo.ChangeSet;
        throw error;
      }
    case "changes.content": {
      const { set, side, offset } = params as Servo.ReadChangedContent;
      return server.ask("workspaces.file_content", { folder, file: set.files[0]!, side, offset });
    }
    default: {
      const { set, around } = params as Servo.ReadFileChanges;
      return server.ask("workspaces.file_changes", { folder, file: set.files[0]!, around });
    }
  }
}

/** More unchanged lines than any file that is compared has. */
const ALL = 0x7fffffff;

/** How a file differs, with all of its lines, so that they can be unfolded. */
export async function readLines(asks: Asks, set: Servo.ChangeSet, file: Servo.ChangedFile): Promise<Shown> {
  const own = { ...set, files: [file] };
  // Every line of a file that is new or gone is changed.
  const hasMore = file.status !== "added" && file.status !== "deleted";
  try {
    const [near, all] = await Promise.all([
      asks.ask("changes.file", { set: own }),
      hasMore ? asks.ask("changes.file", { set: own, around: ALL }).catch(() => null) : null,
    ]);
    return shownOf(near, file, all);
  } catch (error) {
    return { is: "failed", problem: Problem.of(error) };
  }
}

/** `all` is the same with every line of the file. */
export function shownOf(it: Servo.FileDiff, file: { path: string; status: Servo.ChangeStatus }, all: Servo.FileDiff | null = null): Shown {
  if (it.kind === "hunks" && it.hunks.length) {
    const language = languageOf(file.path);
    const hasAll = all?.kind === "hunks" && all.hunks.length === 1;
    const of = (hunks: Servo.Hunk[], near: Servo.Hunk[]) => (hasAll ? new Diff(hunks, language, near) : new Diff(near, language));
    const every = hasAll ? all.hunks : [];
    const code = codeOf(file.path) ?? "";
    const diff = of(every, it.hunks);
    // A key can also stand in a file whose name doesn't say so.
    if (!isSecret((hasAll ? every : it.hunks).flatMap((hunk) => hunk.lines.map((line) => line.text)).join("\n"), code)) return { is: "lines", diff };
    const hidden = withoutValues(every, code);
    return { is: "lines", diff, hidden: of(hidden, hidden[0] ? linesFrom(hidden[0], it.hunks) : withoutValues(it.hunks, code)) };
  }
  return {
    is: "words", isBinary: it.kind === "binary",
    text:
      it.kind === "binary" ? "This file has no lines to show."
      : it.kind === "filtered" ? "A git filter stands before this file, such as Git LFS, so its lines can’t be compared."
      : it.kind === "too_large" ? "This file is too large, or too much of it changed, to show its lines here."
      : it.kind !== "hunks" ? "This Servo is newer than the app. Update the app to see this file."
      : file.status === "added" || file.status === "deleted" ? "This file is empty."
      : file.status === "renamed" ? "Only its name changed."
      : "Only its permissions changed.",
  };
}

/** What a view is called. An agent has a name of its own. */
export const viewName = (view: Servo.ChangeView, agents: Servo.AgentInfo[] = []): string =>
  view.kind === "turn" ? "Last turn"
  : view.kind === "uncommitted" ? "Uncommitted"
  : view.kind === "session" ? "This session"
  : view.kind === "branch" ? "This branch"
  : view.kind === "commit" ? `Commit ${view.id.slice(0, 7)}`
  : view.kind === "agent" ? `${agents.find((it) => it.id === view.id)?.label ?? `Agent ${view.id}`}’s worktree`
  : "Another view";
