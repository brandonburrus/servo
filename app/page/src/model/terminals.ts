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
  /** The command that ended last, and what it printed. */
  readonly last?: string;
  end(): void;
}

/** Hears how the command goes that the app gave to a terminal. */
export interface Follower {
  shows(bytes: Uint8Array): void;
  /** Something began to run, which is that command or a later one of the owner's. */
  begins(): void;
  /** It ended with this code, if the shell says one. */
  ends(code: number | null): void;
  /** Its tab is gone, or its shell. */
  leaves(): void;
}

/** A shell that ends so soon after it began has something to say about that. */
const TOO_SOON = 2_000;
/** So long after its prompt, a shell has said whether it takes pasted text. A slow prompt says it later. */
const SAYS_SO = 1_500;
/** The shells that the app has say where a command begins, and how often to wait that long for the first of it. */
const MARKED = ["bash", "zsh", "fish"];
const LOOKS_MOST = 10;
/** The key that takes away what stands at a prompt, in every shell. */
const CLEARS = "\x15";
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
  follower: Follower | null = null;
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
      this.gives();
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
    if (it instanceof Uint8Array) {
      this.shows(it);
      return this.follower?.shows(it);
    }
    if ("over" in it) {
      this.isOver = true;
      this.follower?.leaves();
      this.runs = null;
      this.isBusy = false;
      // What it said last is there to read.
      if (!this.isTypedIn && Date.now() - this.began < TOO_SOON) this.problem = "The shell ended as soon as it began";
    } else {
      // A shell without marks says no more than this.
      if (!this.isMarked && it.runs && !this.runs && this.waiting === null) this.follower?.begins();
      if (!this.isMarked && !it.runs && this.runs) this.follower?.ends(null);
      this.runs = it.runs;
    }
    this.says();
  }
  private says() {
    if (!this.runs && !this.isBusy) this.isAsked = false;
    this.changed();
    this.tell(this);
  }

  /** What the shell shows got to a mark. */
  marks(is: "A" | "B" | "C" | "D", code: number | null = null) {
    const wasBusy = this.isBusy;
    // A shell runs a line that it can't read without saying that it began.
    const wasGiven = this.isGiven && this.isMarked;
    this.isBusy = is === "C";
    if (is !== "C" && is !== "D") return;
    // What runs before the shell got the command is something else.
    // Several lines that were given at once each begin, and end as one.
    if (this.isBusy && !wasBusy) this.isAfter = this.waiting === null;
    if (this.isBusy) void (!wasBusy && this.isAfter && this.follower?.begins());
    else if (wasBusy ? this.isAfter : wasGiven) this.follower?.ends(code);
    this.isGiven = false;
    this.isMarked = true;
    this.takesPaste = false;
    this.hasPut = false;
    this.hasTyped = false;
    if (this.isBusy) this.cantTake = false;
  }
  /** Whether what runs began after all that was to run went to the shell. */
  private isAfter = true;
  /** The shell said whether it takes text as pasted, which runs none of it. What ran before can have left the terminal so, and doesn't count. */
  pastes(is: boolean) {
    this.takesPaste = is && this.isMarked;
    this.gives();
  }
  private takesPaste = false;
  /** Whether its first prompt came, before which the owner's own files can say anything. */
  private isMarked = false;
  /** Whether something was put at the prompt that is there now. */
  private hasPut = false;
  /** Whether it was given lines that it would run at once, so that it didn't get them. */
  cantTake = false;
  /** What goes to the prompt once there is one. */
  private waiting: string | null = null;
  /** Whether that is to run as soon as it is there. */
  private isToRun = false;
  private waits: ReturnType<typeof setTimeout> | undefined;
  /** Whether nothing runs in it, as far as it says. */
  get isIdle() {
    return this.runs === null && !this.isBusy && !this.isOver && !this.problem;
  }
  /** Whether nothing stands at its prompt either, as far as the app knows. A command there would run together with what is given to it. */
  get isClean() {
    return this.isIdle && !this.hasPut && !this.hasTyped && this.waiting === null;
  }
  private hasTyped = false;
  /** Whether what was to run went to the shell, which did not say yet that it began. */
  private isGiven = false;
  /** The owner pressed a key in it. */
  typed() {
    this.isTypedIn = true;
    this.hasTyped = true;
  }
  /** Put `text` at the prompt, where the owner can read and change it. None of it runs before they press Return. */
  puts(text: string) {
    this.isToRun = false;
    this.takes(text);
  }
  /** Run `text`, which the owner asked for, in a terminal that `isClean`. */
  runsNow(text: string) {
    this.isToRun = true;
    this.looks = 0;
    this.waiting = null;
    this.takes(text);
  }
  /** Stop what runs or was to run. */
  stops() {
    clearTimeout(this.waits);
    if (this.waiting === null) this.write("\x03");
    this.waiting = null;
  }
  private looks = 0;
  /** Whether its shell may still be reading the owner's own files, where a program could take what is typed. */
  private get isStarting() {
    return this.isToRun && !this.isMarked && (this.runs !== null || (MARKED.includes(this.shells.shell) && (this.looks += 1) < LOOKS_MOST));
  }
  private takes(text: string) {
    this.waiting = this.waiting === null ? text : `${this.waiting}\n${text}`;
    this.cantTake = false;
    this.gives();
    clearTimeout(this.waits);
    if (this.waiting !== null) this.waits = setTimeout(this.givesUp, SAYS_SO);
  }
  /** Give what waits to the shell, once its prompt reads what is pasted. Before that, a line break would run what is before it. */
  private gives() {
    if (this.waiting === null || !this.pty || this.isBusy || !this.takesPaste) return;
    const text = this.waiting;
    clearTimeout(this.waits);
    this.waiting = null;
    this.isGiven = this.isToRun;
    if (this.isToRun) this.pty.write(`${CLEARS}${pasted(text)}\r`);
    else this.pty.write(pasted(this.hasPut ? `\n${text}` : text));
    this.hasPut = !this.isToRun;
    if (!this.cantTake) return;
    this.cantTake = false;
    this.says();
  }
  /** The shell said nothing of pasted text. One line can't run without Return, and more wait until it does. */
  private givesUp = () => {
    if (this.waiting === null || this.isBusy || this.isOver || this.problem) return;
    if (!this.pty || this.isStarting) return void (this.waits = setTimeout(this.givesUp, SAYS_SO));
    const line = cleaned(this.waiting);
    if (!line.includes("\n")) {
      this.waiting = null;
      this.isGiven = this.isToRun;
      this.pty.write(`${this.isToRun ? CLEARS : ""}${line.replace(/\t/g, "  ")}${this.isToRun ? "\r" : ""}`);
    } else {
      this.cantTake = true;
      this.says();
    }
  };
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
    this.follower?.leaves();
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

  plus(folder = this.folder()) {
    const it = new Terminal((this.last += 1), folder, this.shells, this.hears);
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

/** What the model wrote can have keys in it that do something, such as Return or the end of what is pasted. They are left out. */
const cleaned = (text: string) => text.replace(/\r\n?/g, "\n").replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "").replace(/\n+$/, "");
/** `text` as a shell gets what is pasted, of which it runs nothing. */
export const pasted = (text: string) => `\x1b[200~${cleaned(text).replace(/\n/g, "\r")}\x1b[201~`;

/** Which part of what a shell shows a mark (OSC 133) begins: the prompt, what is typed, the output, or nothing. With "+" and "-" it says whether it takes pasted text. */
export type Part = "A" | "B" | "C" | "D" | "+" | "-";

/** Finds the marks in what a shell shows, also in one that two parts of it share. */
export class Marks {
  private head = "";

  /** The places right after each mark in `bytes`. */
  in(bytes: Uint8Array): { at: number; is: Part; code?: number }[] {
    const found: { at: number; is: Part; code?: number }[] = [];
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
      if (head === PASTES) {
        if (byte === 0x68 || byte === 0x6c) found.push({ at: at + 1, is: byte === 0x68 ? "+" : "-" });
        head = "";
      } else if (PASTES.startsWith(next)) head = next;
      else if (head.length < START.length) head = START.startsWith(next) ? next : "";
      else if (byte === 0x07 || (byte === 0x5c && head.endsWith("\x1b"))) {
        // Of what stands after the letter only the code counts that a command ended with.
        const is = head[START.length] as Part;
        const code = is === "D" ? /^;(\d+)/.exec(head.slice(START.length + 1))?.[1] : undefined;
        if ("ABCD".includes(is)) found.push({ at: at + 1, is, ...(code ? { code: Number(code) } : {}) });
        head = "";
      } else if (head.endsWith("\x1b")) head = "";
      // Some shells put the whole command behind the letter, and nothing that far back counts.
      else if (head.length < 200) head = next;
    }
    this.head = head;
    return found;
  }
}
const START = "\x1b]133;";
const PASTES = "\x1b[?2004";

/** What a key types that the terminal would take for a shortcut: with Option, a Mac types characters such as `@` or `|`. */
export function typedBy(key: Pick<KeyboardEvent, "key" | "altKey" | "ctrlKey" | "metaKey">, isMac: boolean): string | null {
  return isMac && key.altKey && !key.ctrlKey && !key.metaKey && [...key.key].length === 1 ? key.key : null;
}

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
