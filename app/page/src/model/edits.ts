import { type EditorState, Text, Transaction, type TransactionSpec } from "@codemirror/state";
import type * as Servo from "servo-protocol";
import { type Colored, colored } from "./colors";
import { Diff, languageOf } from "./diff";
import { changesOf, hunkBetween, joined } from "./line-diff";
import { Problem, type Server } from "./server";
import { Store } from "./store";

/** What another one wrote into the file while the owner edited it. */
export interface Theirs {
  /** There is none when the file is gone. */
  text: string | null;
  hash: string | null;
  isServo: boolean;
}

/** Unsaved text, as the app keeps it on the disk. */
interface Kept {
  text: string;
  hash: string | null;
}

/** More than this is only kept while the app is open. */
const KEPT_MOST = 1_000_000;
/** Colors are read for so many characters at once, as in a change. */
const PIECE = 50_000;

/** The text is saved when nothing was typed for this long. */
const REST = 700;

const linesOf = (doc: Text) => doc.toString().split("\n");
/** How the lines of `text` end, when all of them do so. */
const endingOf = (text: string) => (/\r\n/.test(text) && !/(^|[^\r])\n|\r(?!\n)/.test(text) ? "\r\n" : "\n");

/** A text file that is shown, with what the owner changed in it and did not save yet. */
export class Edit extends Store {
  /** The text in the editor. */
  doc: Text;
  /** Someone else wrote the file meanwhile, and the owner has to choose. */
  theirs: Theirs | null = null;
  problem: Problem | null = null;
  /** What the editor keeps, such as the steps to undo. Without one, nothing was shown yet. */
  state: EditorState | null = null;
  /** Whether Servo can be who changes the file now, as the session that shows it knows. */
  isAtWork = () => false;
  /** Hands a change to the editor while it is shown. */
  dispatch: ((spec: TransactionSpec) => void) | null = null;
  /** What the editor says while it is shown. */
  hears: ((update: { state: EditorState; docChanged: boolean; selectionSet: boolean }) => void) | null = null;
  /** Puts the caret into the text while it is shown. */
  focus: (() => void) | null = null;
  wantsFocus = false;
  /** The text on the disk, and nothing when there is no file any more. */
  private base: Text | null;
  private ending: string;
  private was = false;

  constructor(
    readonly root: string, readonly path: string, text: string, public hash: string | null,
    private readonly server: () => Server, private readonly tell: (it: Edit) => void,
  ) {
    super();
    this.ending = endingOf(text);
    this.base = this.doc = this.split(text);
  }

  /** The owner goes on typing, also when the text is shown only a moment later. */
  toText() {
    this.wantsFocus = !this.focus;
    this.focus?.();
  }

  /** Unsaved text from before, over the file that it was made of. */
  restore(text: string) {
    this.ending = endingOf(text);
    this.doc = this.split(text);
    this.look();
  }
  /** Unsaved text from before, made of a file with another `hash`. That one is not known any more, so nothing can be joined. */
  restoreOver(text: string, hash: string | null) {
    const [disk, now] = [this.text, this.hash];
    this.hash = hash;
    this.isLost = true;
    this.restore(text);
    this.take(disk, now, false);
  }
  /** Whether `base` is not the text with `hash`. */
  private isLost = false;

  get isUnsaved() {
    return this.was;
  }
  /** Whether it stays unsaved until the owner does something. */
  get isStuck() {
    return !!this.theirs || !!this.problem;
  }

  /** The text with the line endings that the file has. */
  get text(): string {
    return this.textOf(this.doc);
  }

  /** What ends a line for the editor, where a return that stands alone is a part of the text. */
  get separator(): string | null {
    return this.ending === "\n" && this.doc.toString().includes("\r") ? "\n" : null;
  }

  private split = (text: string) => Text.of(text.split(this.ending));
  private textOf = (doc: Text) => doc.sliceString(0, doc.length, this.ending);

  /** The editor has another state now. */
  saw(state: EditorState) {
    this.state = state;
    if (state.doc === this.doc) return;
    this.doc = state.doc;
    this.look();
  }

  private look() {
    const is = !this.base || !this.doc.eq(this.base);
    clearTimeout(this.timer);
    if (is && !this.theirs) this.timer = setTimeout(() => void this.save(), REST);
    if (!is) this.problem = null;
    const isOther = is !== this.was;
    this.was = is;
    this.tell(this);
    if (isOther) this.changed();
  }

  /** Put `text` in the place of what is shown. Only the lines that differ change, so the caret and the view stay where they are. */
  private put(next: Text, canUndo: boolean) {
    if (!next.eq(this.doc)) {
      const { doc } = this;
      const start = (at: number) => (at < doc.lines ? doc.line(at + 1).from : doc.length + 1);
      const spec: TransactionSpec = {
        changes: changesOf(linesOf(doc), linesOf(next)).map(({ from, to, lines }) =>
          // The last line has no break after it, so the one before it goes along.
          to < doc.lines ? { from: start(from), to: start(to), insert: Text.of([...lines, ""]) }
          : from ? { from: start(from) - 1, to: doc.length, insert: Text.of(lines.length ? ["", ...lines] : [""]) }
          : { from: 0, to: doc.length, insert: Text.of(lines.length ? lines : [""]) }),
        annotations: Transaction.addToHistory.of(canUndo),
      };
      if (this.dispatch) this.dispatch(spec);
      else if (this.state) this.saw(this.state.update(spec).state);
      else this.doc = next;
    }
    this.look();
    this.changed();
  }

  /** The file has this text on the disk now. */
  take(text: string, hash: string | null, isServo: boolean) {
    // Saving ends first, and then it is read again.
    if (this.isSaving) return void (this.hasMissed = true);
    if (hash === this.hash && this.base) {
      if (!this.theirs) return;
      this.theirs = null;
      this.base = this.split(text);
      this.isLost = false;
      this.look();
      return this.changed();
    }
    if (!this.was || text === this.text) return this.is(text, hash, false);
    if (this.theirs?.hash === hash && this.theirs.text !== null) return;
    // Each may have changed other lines.
    const both = this.base && !this.isLost && endingOf(text) === this.ending && joined(linesOf(this.base), linesOf(this.doc), linesOf(this.split(text)));
    if (both) {
      this.base = this.split(text);
      this.hash = hash;
      this.theirs = null;
      return this.put(Text.of(both), false);
    }
    this.theirs = { text, hash, isServo };
    this.look();
    this.changed();
  }

  /** The file is not there any more. */
  gone(isServo: boolean) {
    if (this.isSaving) return void (this.hasMissed = true);
    if (!this.base || (this.theirs && this.theirs.text === null)) return;
    this.theirs = { text: null, hash: null, isServo };
    this.look();
    this.changed();
  }

  private is(text: string, hash: string | null, canUndo: boolean) {
    this.ending = endingOf(text);
    this.base = this.split(text);
    this.isLost = false;
    this.hash = hash;
    this.theirs = null;
    this.problem = null;
    this.put(this.base, canUndo);
  }

  /** Take the other one's text. Undo brings the owner's back. */
  useTheirs() {
    const { theirs } = this;
    if (theirs?.text != null) this.is(theirs.text, theirs.hash, true);
  }

  /** The owner's text takes the place of the other one. */
  keepMine(): Promise<void> {
    const { theirs } = this;
    if (theirs) {
      this.theirs = null;
      this.hash = theirs.hash;
      this.base = theirs.text === null ? null : this.split(theirs.text);
      this.isLost = false;
      this.look();
      this.changed();
    }
    return this.save();
  }

  /** Put the text on the disk, now and not only when the owner rests. Another one's text is never written over. */
  save(): Promise<void> {
    if (this.saving) return this.saving.then(() => this.save());
    return (this.saving = this.write().finally(() => (this.saving = null)));
  }
  private saving: Promise<void> | null = null;
  private timer: ReturnType<typeof setTimeout> | undefined;
  /** The disk said something while the text was saved. */
  private hasMissed = false;
  /** Counts what a reader of the file can have seen half of. */
  steps = 0;

  get isSaving() {
    return this.steps % 2 === 1;
  }

  private async write() {
    clearTimeout(this.timer);
    if (!this.was || this.theirs) return;
    const { doc, root, path, hash } = this;
    this.steps += 1;
    this.hasMissed = false;
    let problem: Problem | null = null;
    try {
      const it = await this.server().ask("files.write", { root, path, text: this.textOf(doc), ...(hash === null ? {} : { sha256: hash }) });
      this.hash = it.sha256;
      this.base = doc;
    } catch (error) {
      problem = Problem.of(error);
    }
    this.steps += 1;
    const isOther = problem?.code === "changed";
    // Servo is starting again, and then it is tried once more.
    this.problem = isOther || problem?.code === "gone" ? null : problem;
    this.look();
    if (this.problem) clearTimeout(this.timer);
    this.changed();
    if (isOther || this.hasMissed) await this.read();
  }

  private async read() {
    const { root, path } = this;
    try {
      const it = await this.server().ask("files.read", { root, path });
      if (it.kind === "text") this.take(it.text ?? "", it.sha256 ?? null, this.isAtWork());
      else this.problem = new Problem("This file is no text any more");
    } catch (error) {
      const problem = Problem.of(error);
      if (problem.code === "not_found") this.gone(this.isAtWork());
      else if (problem.code !== "gone") this.problem = problem;
    }
    this.changed();
  }

  /** From the other one's text to the owner's. */
  compared(): Diff | null {
    if (this.theirs?.text == null) return null;
    const { whole, changed } = hunkBetween(this.theirs.text.split(/\r?\n/), this.doc.toString().split("\n"));
    return new Diff([whole], languageOf(this.path), changed);
  }

  /** What the owner selected, as it goes with a message. A line that has only its break in the selection is not in it. */
  excerpt(from: number, to: number, path: string): { excerpt: Servo.Excerpt; name: string } | null {
    const { doc } = this;
    let [first, last] = [doc.lineAt(from), doc.lineAt(to)];
    if (last.number > first.number && to === last.from) last = doc.line(last.number - 1);
    if (last.number > first.number && from === first.to && first.length) first = doc.line(first.number + 1);
    const text = doc.sliceString(Math.max(from, first.from), Math.min(to, last.to));
    const isPart = from > first.from || to < last.to;
    if (from === to || (isPart && !text)) return null;
    return {
      excerpt: { path, first: first.number, last: last.number, text, ...(isPart ? { part: true } : {}) },
      name: last.number > first.number ? `Lines ${first.number} to ${last.number}` : `Line ${first.number}`,
    };
  }

  /** The colors of the lines from `first` to `last`, each with where it begins. Many are read at once, because a string or a comment can be long. */
  colors(doc: Text, first: number, last: number): { from: number; parts: Colored[] }[] {
    const found: { from: number; parts: Colored[] }[] = [];
    let lines: string[] = [];
    let [start, from, size, number, at] = [1, 0, 0, 0, 0];
    const end = () => {
      if (number >= first && start <= last && lines.length) {
        for (const parts of this.piece(lines.join("\n"))) {
          found.push({ from, parts });
          from += parts.reduce((sum, it) => sum + it.text.length, 0) + 1;
        }
      }
      [lines, size, start, from] = [[], 0, number + 1, at];
    };
    for (const line of doc.iterLines()) {
      if (size + line.length > PIECE) end();
      if (start > last) return found;
      lines.push(line);
      size += line.length + 1;
      at += line.length + 1;
      number += 1;
    }
    end();
    return found;
  }
  /** The pieces that were read last, since most stay the same while one is typed in. */
  private pieces = new Map<string, Colored[][]>();
  private piece(code: string): Colored[][] {
    const known = this.pieces.get(code) ?? colored(code, languageOf(this.path));
    this.pieces.delete(code);
    this.pieces.set(code, known);
    if (this.pieces.size > 4) this.pieces.delete(this.pieces.keys().next().value!);
    return known;
  }
}

/** The files that are open to edit, for all sessions, since two can work in one folder. What is not saved outlives the app. */
export class Edits extends Store {
  private readonly all = new Map<string, Edit>();
  private kept: Record<string, Kept> = {};

  constructor(private readonly server: () => Server, private readonly keep: () => void = () => {}) {
    super();
  }

  load(kept: Record<string, Kept>) {
    this.kept = { ...kept };
    this.changed();
  }
  /** What is not saved, for the disk. */
  get unsaved(): Record<string, Kept> {
    const kept = { ...this.kept };
    for (const [key, it] of this.all) {
      if (it.isUnsaved && it.doc.length <= KEPT_MOST) kept[key] = { text: it.text, hash: it.hash };
      else delete kept[key];
    }
    return kept;
  }

  /** Whether the file waits for its owner. What is only saved a moment later does not. */
  isStuck(root: string | null, path: string): boolean {
    const key = `${root}/${path}`;
    return this.all.get(key)?.isStuck ?? key in this.kept;
  }
  hasStuck(root: string | null, folder: string): boolean {
    const start = `${root}/${folder}/`;
    return Object.keys(this.kept).some((it) => it.startsWith(start)) || [...this.all].some(([key, it]) => it.isStuck && key.startsWith(start));
  }

  /** Save all that can be, as before the app ends. */
  async save() {
    await Promise.all([...this.all.values()].map((it) => it.save()));
  }

  of(root: string, path: string): Edit | null {
    return this.all.get(`${root}/${path}`) ?? null;
  }

  /** The file at `path` has this text on the disk. */
  read(root: string, path: string, text: string, hash: string | null, isServo: boolean): Edit {
    const key = `${root}/${path}`;
    let it = this.all.get(key);
    if (it) {
      it.take(text, hash, isServo);
      return it;
    }
    const kept = this.kept[key];
    it = new Edit(root, path, text, hash, this.server, (one) => this.saw(one));
    this.all.set(key, it);
    if (kept) {
      delete this.kept[key];
      // It can have changed while the app was closed.
      if (kept.hash === hash) it.restore(kept.text);
      else it.restoreOver(kept.text, kept.hash);
    }
    return it;
  }

  /** The unsaved text of a file that is not there any more, or nothing. */
  gone(root: string, path: string, isServo: boolean): Edit | null {
    const key = `${root}/${path}`;
    if (!this.all.has(key) && this.kept[key]) this.read(root, path, "", null, false);
    const it = this.all.get(key);
    if (!it?.isUnsaved) {
      this.all.delete(key);
      return null;
    }
    it.gone(isServo);
    return it;
  }

  /** The owner looks at another file. */
  leave(root: string, path: string) {
    const it = this.of(root, path);
    if (!it || it.isUnsaved || it.dispatch || it.isSaving) return;
    this.all.delete(`${root}/${path}`);
    this.known.delete(it);
  }

  drop(it: Edit) {
    this.all.delete(`${it.root}/${it.path}`);
    this.keep();
    this.changed();
  }

  private readonly known = new Map<Edit, string>();
  /** Counts how often a file was saved, for those who show what changed. */
  saves = 0;
  private saw(it: Edit) {
    const said = `${it.isUnsaved} ${it.isStuck} ${it.hash}`;
    if (it.isUnsaved || this.known.get(it)?.startsWith("true")) this.keep();
    if (this.known.get(it) === said) return;
    if (this.known.get(it)?.startsWith("true") && !it.isUnsaved) this.saves += 1;
    this.known.set(it, said);
    // It tells so while a view is drawn, too.
    queueMicrotask(() => this.changed());
  }
}

/** Stands for no file, where a view follows the one that is shown. */
export const NONE = new Edit("", "", "", null, () => null!, () => {});
