import { Store } from "./store";

/** What a shell says: what it shows, what runs in it, or that it is over. */
export type Heard = Uint8Array | { runs: string | null } | { over: true };

/** A shell of the owner's, with a terminal of its own. */
export interface Pty {
  write(text: string): void;
  /** What it showed is drawn, so it can show more. */
  taken(): void;
  resize(columns: number, rows: number): void;
  close(): void;
}
/** Starts the owner's shells. */
export interface Shells {
  /** The name of their login shell, such as `zsh`. */
  readonly shell: string;
  open(folder: string, columns: number, rows: number, heard: (it: Heard) => void): Promise<Pty>;
}

/** What draws one. It is kept while its tab is not in view. */
export interface Drawn {
  /** Whether the keyboard is in it. */
  readonly hasFocus: boolean;
  /** Whether the shell takes text as pasted, which runs none of it. */
  readonly takesPaste: boolean;
  end(): void;
}

/** A shell that ends so soon after it began has something to say about that. */
const TOO_SOON = 2_000;
/** So long after its prompt, a shell that says nothing of pasted text reads keys. */
const READS = 250;
/** So much of what a command printed goes with a message at most, half from its start and half from its end. */
export const TEXT_MOST = 64 * 1024;

export class Terminal extends Store {
  /** What the owner calls it. Until then it is named after what runs. */
  given: string | null = null;
  runs: string | null = null;
  /** Whether a command began and did not end, which is known before its name is. */
  isBusy = false;
  isOver = false;
  /** Whether the owner pressed a key in it. */
  isTypedIn = false;
  /** Why it did not start. */
  problem: string | null = null;
  drawn: Drawn | null = null;
  /** The owner wants to close it, and something runs in it. */
  isAsked = false;
  /** Gets what the shell shows. */
  shows: (bytes: Uint8Array) => void = () => {};
  private pty: Pty | null = null;
  private began = 0;
  private isEnded = false;

  constructor(readonly id: number, readonly folder: string, private readonly shells: Shells, private readonly tell: (it: Terminal) => void) {
    super();
  }

  get name() {
    return this.given ?? this.runs ?? this.shells.shell;
  }

  async begin(columns: number, rows: number) {
    if (this.began) return;
    this.began = Date.now();
    try {
      const pty = await this.shells.open(this.folder, columns, rows, (it) => this.heard(it));
      if (this.isEnded) return pty.close();
      this.pty = pty;
    } catch (error) {
      this.fails(error instanceof Error ? error.message : String(error));
    }
  }
  fails(problem: string) {
    this.problem = problem;
    this.says();
  }

  private heard(it: Heard) {
    if (this.isEnded) return;
    if (it instanceof Uint8Array) return this.shows(it);
    if ("over" in it) {
      this.isOver = true;
      this.runs = null;
      this.isBusy = false;
      // What it said last is there to read.
      if (!this.isTypedIn && Date.now() - this.began < TOO_SOON) this.problem = "The shell ended as soon as it began";
    } else this.runs = it.runs;
    this.says();
  }
  private says() {
    if (!this.runs && !this.isBusy) this.isAsked = false;
    this.changed();
    this.tell(this);
  }

  /** A command began or ended. */
  marks(isBusy: boolean) {
    this.isBusy = isBusy;
    this.prompted = isBusy ? null : Date.now();
  }
  /** When it showed its last prompt, while that waits for a command. */
  private prompted: number | null = null;
  /** What goes to the prompt once there is one. */
  private waiting: string | null = null;
  private waits: ReturnType<typeof setTimeout> | undefined;
  /** Whether nothing runs in it, as far as it says. */
  get isIdle() {
    return this.runs === null && !this.isBusy && !this.isOver && !this.problem;
  }
  /** Put `text` at the prompt, where the owner can read and change it. None of it runs before they press Return. */
  puts(text: string) {
    this.waiting = text;
    this.gives();
  }
  /** Give what waits to the shell, when it can take it. What draws it calls this after each thing that the shell showed. */
  gives() {
    clearTimeout(this.waits);
    if (this.waiting === null || !this.pty || this.prompted === null) return;
    const isPaste = !!this.drawn?.takesPaste;
    const left = this.prompted + READS - Date.now();
    if (!isPaste && left > 0) return void (this.waits = setTimeout(() => this.gives(), left));
    this.pty.write(asTyped(this.waiting, isPaste));
    this.waiting = null;
  }
  write(text: string) {
    this.pty?.write(text);
  }
  taken() {
    this.pty?.taken();
  }
  resize(columns: number, rows: number) {
    this.pty?.resize(columns, rows);
  }

  rename(name: string) {
    this.given = name.trim() || null;
    this.says();
  }
  asks(is: boolean) {
    this.isAsked = is;
    this.says();
  }
  end() {
    this.isEnded = true;
    clearTimeout(this.waits);
    this.pty?.close();
    this.drawn?.end();
    this.drawn = null;
  }
}

/** The terminals of a session, in the order of their tabs. */
export class Terminals extends Store {
  all: Terminal[] = [];
  shown: Terminal | null = null;
  /** The keyboard belongs into the one that is shown, as soon as it is there. */
  wantsKeys = false;
  private last = 0;

  constructor(private readonly shells: Shells, private readonly folder: () => string) {
    super();
  }

  /** Those with something that runs. */
  get running(): Terminal[] {
    return this.all.filter((it) => it.runs !== null);
  }

  plus() {
    const it = new Terminal((this.last += 1), this.folder(), this.shells, this.hears);
    this.all = [...this.all, it];
    this.pick(it);
  }
  /** Put `text` at a prompt: in the one that is shown, or else in one where nothing runs, or in a new one. */
  puts(text: string) {
    const free = [this.shown, ...this.all].find((it) => it?.isIdle);
    if (free) this.pick(free);
    else this.plus();
    this.shown!.puts(text);
  }
  /** Show one, and begin the first. */
  opened() {
    if (this.shown) this.pick(this.shown);
    else this.plus();
  }
  pick(it: Terminal) {
    this.shown = it;
    this.wantsKeys = true;
    this.changed();
  }
  hasKeys() {
    this.wantsKeys = false;
  }

  /** Close it, after a question when something runs in it. */
  close(it: Terminal) {
    if (it.runs === null && !it.isBusy) return this.drop(it);
    this.pick(it);
    it.asks(true);
  }
  drop(it: Terminal, wantsKeys = true) {
    const at = this.all.indexOf(it);
    if (at < 0) return;
    it.end();
    this.all = this.all.filter((one) => one !== it);
    if (this.shown === it) {
      this.shown = this.all[at] ?? this.all[at - 1] ?? null;
    }
    if (wantsKeys) this.wantsKeys = this.shown !== null;
    this.changed();
  }
  /** Put `it` where `other` is. */
  move(it: Terminal, other: Terminal) {
    const to = this.all.indexOf(other);
    const rest = this.all.filter((one) => one !== it);
    if (to < 0 || it === other) return;
    this.all = [...rest.slice(0, to), it, ...rest.slice(to)];
    // The pointer left the keyboard with the tab, where a space would press it.
    this.wantsKeys = true;
    this.changed();
  }
  end() {
    for (const it of this.all) it.end();
    this.all = [];
    this.shown = null;
    this.changed();
  }

  private hears = (it: Terminal) => {
    // Its shell was left, such as with `exit`.
    if (it.isOver && !it.problem) this.drop(it, it.drawn?.hasFocus ?? false);
    else this.changed();
  };
}

/**
 * `text` as a shell gets it so that no line of it runs. One that takes pasted text is told where that begins and ends. Any
 * other gets each line break after Control-V, with which a shell takes the next key for what it is. What the model wrote can
 * have keys in it that do something, which are left out.
 */
export function asTyped(text: string, isPaste: boolean): string {
  const own = text.replace(/\r\n?/g, "\n").replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "").replace(/\n+$/, "");
  return isPaste ? `\x1b[200~${own.replace(/\n/g, "\r")}\x1b[201~` : own.replace(/\t/g, "  ").replace(/\n/g, "\x16\n");
}

/** Which part of what a shell shows a mark (OSC 133) begins: the prompt, what is typed, the output, or nothing. */
export type Part = "A" | "B" | "C" | "D";

/** Finds the marks in what a shell shows, also in one that two parts of it share. */
export class Marks {
  private head = "";

  /** The places right after each mark in `bytes`. */
  in(bytes: Uint8Array): { at: number; is: Part }[] {
    const found: { at: number; is: Part }[] = [];
    let { head } = this;
    for (let at = 0; at < bytes.length; at += 1) {
      // Most of it has none.
      if (!head && (at = bytes.indexOf(0x1b, at)) < 0) break;
      const byte = bytes[at]!;
      if (byte === 0x1b) {
        // One mark can end with `ESC \`.
        head = head.length > START.length ? `${head}\x1b` : "\x1b";
        continue;
      }
      const next = head + String.fromCharCode(byte);
      if (head.length < START.length) head = START.startsWith(next) ? next : "";
      else if (byte === 0x07 || (byte === 0x5c && head.endsWith("\x1b"))) {
        // What stands after the letter, such as how the command ended, says nothing here.
        const is = head[START.length] as Part;
        if ("ABCD".includes(is)) found.push({ at: at + 1, is });
        head = "";
      } else head = head.endsWith("\x1b") || head.length > 200 ? "" : next;
    }
    this.head = head;
    return found;
  }
}
const START = "\x1b]133;";

/** What a key types that the terminal would take for a shortcut: with Option, a Mac types characters such as `@` or `|`. */
export function typedBy(key: Pick<KeyboardEvent, "key" | "altKey" | "ctrlKey" | "metaKey">, isMac: boolean): string | null {
  return isMac && key.altKey && !key.ctrlKey && !key.metaKey && [...key.key].length === 1 ? key.key : null;
}
/** Whether a key belongs to the app: `⌘` with anything, and `⌃` with the backtick, which shows and hides the terminal. */
export const isOfApp = (key: Pick<KeyboardEvent, "code" | "ctrlKey" | "metaKey">) =>
  key.metaKey || (key.ctrlKey && key.code === "Backquote");

/** `lines` as one text of at most `most` characters, from both of its ends. `lineAt` is only asked for what is taken. */
export function shortened(count: number, lineAt: (n: number) => string, most = TEXT_MOST): string {
  const [first, last]: [string[], string[]] = [[], []];
  let [from, to, size] = [0, count, 0];
  while (from < to && size < most / 2) size += first[first.push(lineAt(from++)) - 1]!.length + 1;
  size = 0;
  while (from < to && size < most / 2) size += last[last.push(lineAt(--to)) - 1]!.length + 1;
  const left = to - from;
  return [...first, ...(left ? [`[${left} lines are left out here]`] : []), ...last.reverse()].join("\n");
}
