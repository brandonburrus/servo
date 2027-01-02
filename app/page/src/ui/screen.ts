import type { FitAddon, ITheme, Terminal as Ghostty } from "ghostty-web";
import { Store } from "../model/store";
import { zoomAt } from "./zoom";
import { isOfApp } from "../model/keys";
import { type Drawn, Marks, type Terminal, shortened, typedBy } from "../model/terminals";

/** Only who opens a terminal waits for what draws it. */
let library: Promise<typeof import("ghostty-web")> | null = null;
const load = () =>
  (library ??= import("ghostty-web").then(async (it) => {
    await it.init();
    return it;
  }));

/** The library keeps about as many rows as it is told, and 10,000 have to be there. */
const SCROLLBACK = 12_000;
/** The size of its text, before the owner's choice. */
const POINTS = 12.5;
/** While a command prints, what is under the pointer is looked for this often. */
const LOOKS = 100;
const IS_MAC = navigator.platform.startsWith("Mac");

/**
 * Each prompt gets a link that nobody sees, which leads nowhere. It stays with its row when that wraps anew or older rows go, and
 * so tells which rows a command printed.
 */
const ANCHOR = "servo:";
const anchor = (n: number) => `\x1b]8;id=servo-${n};${ANCHOR}${n}\x1b\\`;
const NO_ANCHOR = "\x1b]8;;\x1b\\";
/** A prompt that begins with a space has it one further. */
const ANCHOR_WITHIN = 2;

/** Rows of a terminal in view, in points from its top. */
export interface Span {
  top: number;
  bottom: number;
}
/** The prompt, the command and what it printed, from the first row to before `end`. */
interface Piece extends Span {
  first: number;
  end: number;
}

/** What draws one terminal. Its element goes in and out of the window, and stays the same. */
export class Screen extends Store implements Drawn {
  readonly element = Object.assign(document.createElement("div"), { className: "tscr" });
  isReady = false;
  /** The command under the pointer. */
  piece: Piece | null = null;
  /** What is selected, once the button is up. */
  picked: Span | null = null;
  private it: Ghostty | null = null;
  private fits: FitAddon | null = null;
  private readonly marks = new Marks();
  private readonly text = new TextEncoder();
  private prompts = 0;
  /** Where the pointer is, from the top. */
  private pointer: number | null = null;
  private looked = 0;
  private looking: ReturnType<typeof setTimeout> | null = null;
  private isEnded = false;
  /** Whether a button of the mouse is held, so that something may still be selected. */
  private isHeld = false;
  private readonly gone = new AbortController();
  private linkAt: (row: number, column: number) => string | null = () => null;

  constructor(private readonly of: Terminal, private readonly openLink: (url: string) => void) {
    super();
    void this.start().catch((error: unknown) => {
      library = null;
      of.fails(`The terminal can't be drawn: ${error instanceof Error ? error.message : String(error)}`);
    });
  }

  private async start() {
    const { of: own, element } = this;
    const [{ Terminal, FitAddon }] = await Promise.all([load(), document.fonts.load(`${POINTS}px ${face().fontFamily}`)]);
    if (this.isEnded) return;
    const it = new Terminal({
      ...face(), theme: theme(), scrollback: SCROLLBACK, copyOnSelect: false, autoFocus: false, cursorBlink: true,
      onLinkActivate: (url) => this.openLink(url),
    });
    this.it = it;
    it.loadAddon((this.fits = new FitAddon()));
    it.open(element);
    this.hidesAnchors(it);
    this.sharpens(it);
    this.fits.fit();
    this.fits.observeResize();
    it.attachCustomKeyEventHandler((event) => this.isForShell(event));
    it.onData((text) => own.write(text));
    it.onResize(({ cols, rows }) => {
      own.resize(cols, rows);
      this.soon();
    });
    it.onScroll(() => this.look());
    it.onWriteParsed(() => this.soon());
    it.onSelectionChange(() => this.picks());
    const { signal } = this.gone;
    element.addEventListener("pointerdown", () => (this.isHeld = true), { capture: true, signal });
    for (const kind of ["pointerup", "pointercancel"])
      window.addEventListener(kind, () => {
        if (!this.isHeld) return;
        this.isHeld = false;
        this.picks();
      }, { capture: true, signal });
    element.addEventListener("beforecopy", (event) => it.hasSelection() && event.preventDefault());
    element.addEventListener("copy", (event) => {
      if (!it.hasSelection()) return;
      event.clipboardData?.setData("text/plain", it.getSelection());
      event.preventDefault();
    });
    own.shows = (bytes) => it.write(this.anchored(bytes), () => own.taken());
    this.isReady = true;
    this.changed();
    void own.begin(it.cols, it.rows);
  }

  end() {
    this.isEnded = true;
    this.gone.abort();
    if (this.looking) clearTimeout(this.looking);
    this.of.shows = () => {};
    this.it?.dispose();
    this.it = null;
    this.element.remove();
  }

  /** Its place, the colors or the font are other ones. */
  place() {
    const { it } = this;
    if (!it) return;
    const { fontFamily, fontSize } = face();
    const isOther = fontFamily !== it.options.fontFamily || fontSize !== it.options.fontSize;
    it.options = { fontFamily, fontSize, theme: theme() };
    this.sharpens(it);
    this.fits?.fit();
    if (!isOther) return;
    void document.fonts.load(`${POINTS}px ${fontFamily}`).then(() => {
      if (this.isEnded) return;
      it.remeasureFont();
      this.fits?.fit();
    });
  }
  get hasFocus() {
    return this.element.contains(document.activeElement);
  }
  /** A zoomed window has more of the screen's points in each of its own, and only the app knows of the zoom. */
  private sharpens(it: Ghostty) {
    const drawn = it.renderer as unknown as { devicePixelRatio: number; followsWindowDevicePixelRatio: boolean };
    const zoom = zoomAt(root());
    const ratio = window.devicePixelRatio * zoom;
    drawn.followsWindowDevicePixelRatio = zoom === 1;
    if (ratio === drawn.devicePixelRatio) return;
    drawn.devicePixelRatio = ratio;
    it.remeasureFont();
  }
  focus() {
    this.it?.focus();
  }

  private isForShell(event: KeyboardEvent): boolean {
    const it = this.it!;
    if (isOfApp(event, IS_MAC)) {
      if (event.type === "keydown" && !IS_MAC && event.code === "KeyC") {
        event.preventDefault();
        document.execCommand("copy");
      }
      if (event.type === "keydown" && event.metaKey && event.key === "a") {
        event.preventDefault();
        it.selectAll();
        this.picks();
      }
      return false;
    }
    this.of.isTypedIn = true;
    const typed = typedBy(event, IS_MAC);
    if (typed === null) return true;
    event.preventDefault();
    if (event.type === "keydown") it.input(typed, true);
    return false;
  }

  // Which rows belong to which command

  /** What the shell shows, with an anchor from each prompt to where its command begins to print. */
  private anchored(bytes: Uint8Array): Uint8Array {
    const found = this.marks.in(bytes);
    if (!found.length) return bytes;
    const parts: Uint8Array[] = [];
    let from = 0;
    for (const { at, is, code } of found) {
      if (is === "+" || is === "-") {
        this.of.pastes(is === "+");
        continue;
      }
      parts.push(bytes.subarray(from, at));
      from = at;
      if (is === "A") this.prompts += 1;
      parts.push(this.text.encode(is === "A" || is === "B" ? anchor(this.prompts) : NO_ANCHOR));
      this.of.marks(is, code);
    }
    parts.push(bytes.subarray(from));
    const all = new Uint8Array(parts.reduce((size, it) => size + it.length, 0));
    let to = 0;
    for (const it of parts) {
      all.set(it, to);
      to += it.length;
    }
    return all;
  }

  /** The library would underline the anchors under the pointer, as it does with links. */
  private hidesAnchors(it: Ghostty) {
    const native = it.wasmTerm!;
    const [active, past] = [native.getHyperlinkUri.bind(native), native.getScrollbackHyperlinkUri.bind(native)];
    this.linkAt = (row, column) => {
      const before = native.getScrollbackLength();
      return row < before ? past(row, column) : active(row - before, column);
    };
    const shown = (url: string | null) => (url?.startsWith(ANCHOR) ? null : url);
    native.getHyperlinkUri = (row, column) => shown(active(row, column));
    native.getScrollbackHyperlinkUri = (row, column) => shown(past(row, column));
    // It underlines a link by this and by where that is. The second is enough, and knows nothing of anchors.
    it.renderer!.setHoveredHyperlinkId = () => {};
  }

  private anchorOf(row: number): string | null {
    for (let column = 0; column < ANCHOR_WITHIN; column += 1) {
      const url = this.linkAt(row, column);
      if (url?.startsWith(ANCHOR)) return url;
    }
    return null;
  }

  private pieceAt(row: number): Omit<Piece, keyof Span> | null {
    const buffer = this.it!.buffer.active;
    if (buffer.type === "alternate" || row >= buffer.length) return null;
    let first = row;
    let own = this.anchorOf(first);
    while (!own && first > 0) own = this.anchorOf((first -= 1));
    if (!own) return null;
    while (first > 0 && this.anchorOf(first - 1) === own) first -= 1;
    let after = first + 1;
    while (after < buffer.length && this.anchorOf(after) === own) after += 1;
    // It goes to the next prompt, or to where the cursor is while it still prints.
    const last = buffer.baseY + buffer.cursorY + (buffer.cursorX > 0 ? 1 : 0);
    let end = after;
    while (end < last && !this.anchorOf(end)) end += 1;
    while (end > after && !buffer.getLine(end - 1)?.translateToString(true).trim()) end -= 1;
    return end > after && row < end ? { first, end } : null;
  }

  /** The command `piece` and what it printed, without the ends of rows that only this width makes. */
  textOf({ first, end }: Pick<Piece, "first" | "end">): string {
    const buffer = this.it!.buffer.active;
    const native = this.it!.wasmTerm!;
    const before = native.getScrollbackLength();
    const lines: [from: number, to: number][] = [];
    for (let row = first; row < end; row += 1) {
      const isMore = row < before ? native.isScrollbackRowWrapped(row) : native.isRowWrapped(row - before);
      if (isMore && lines.length) lines.at(-1)![1] = row;
      else lines.push([row, row]);
    }
    return shortened(lines.length, (n) => {
      const [from, to] = lines[n]!;
      let text = "";
      for (let row = from; row <= to; row += 1) text += buffer.getLine(row)?.translateToString(row === to) ?? "";
      return text;
    });
  }

  /** The last command that printed something, above the prompt that is there now. */
  get last(): string {
    const buffer = this.it!.buffer.active;
    for (let row = buffer.baseY + buffer.cursorY, now: string | null = null; row >= 0; row -= 1) {
      const own = this.anchorOf(row);
      now ??= own;
      if (!own || own === now) continue;
      const piece = this.pieceAt(row);
      return piece ? this.textOf(piece) : "";
    }
    return "";
  }

  // The pointer and the selection

  /** The pointer is at `y` in the window, or it left. */
  points(y: number | null) {
    this.pointer = y === null ? null : y - this.element.getBoundingClientRect().top;
    this.look();
  }

  private soon() {
    this.looking ??= setTimeout(() => this.look(), Math.max(0, this.looked + LOOKS - performance.now()));
  }

  private get height() {
    return this.it!.renderer!.charHeight;
  }
  /** The first row in view. */
  private get top() {
    return this.it!.buffer.active.baseY - this.it!.getViewportY();
  }
  /** Where the rows are that are in view, or null when none is. */
  private spanOf(first: number, end: number): Span | null {
    const { height, top } = this;
    const [from, to] = [Math.max(first - top, 0), Math.min(end - top, this.it!.rows)];
    return from < to ? { top: from * height, bottom: to * height } : null;
  }

  private look() {
    if (this.looking) clearTimeout(this.looking);
    this.looking = null;
    this.looked = performance.now();
    if (!this.it) return;
    const row = this.pointer === null ? -1 : Math.floor(this.pointer / this.height);
    const piece = row < 0 || row >= this.it.rows || this.it.hasSelection() ? null : this.pieceAt(this.top + row);
    const span = piece && this.spanOf(piece.first, piece.end);
    const next = piece && span ? { ...piece, ...span } : null;
    const picked = this.isHeld ? null : this.pickedNow();
    if (isSame(next, this.piece) && isSame(picked, this.picked)) return;
    this.piece = next;
    this.picked = picked;
    this.changed();
  }

  private picks() {
    this.picked = this.isHeld ? null : this.pickedNow();
    this.look();
    this.changed();
  }
  private pickedNow(): Span | null {
    const at = this.it?.hasSelection() ? this.it.getSelectionPosition() : undefined;
    return at && this.it!.getSelection().trim() ? this.spanOf(at.start.y, at.end.y + 1) : null;
  }
  get selection(): string {
    const lines = (this.it?.getSelection() ?? "").replace(/\s+$/, "").split("\n");
    return shortened(lines.length, (n) => lines[n]!);
  }
  clear() {
    this.it?.clearSelection();
    this.picks();
  }
}

const isSame = (one: object | null, other: object | null) => JSON.stringify(one) === JSON.stringify(other);

const root = () => document.querySelector<HTMLElement>(".sv")!;
function face() {
  const style = getComputedStyle(root());
  return { fontFamily: style.getPropertyValue("--code").trim(), fontSize: POINTS * (Number(style.getPropertyValue("--cz")) || 1) };
}

const LIGHT = {
  red: "var(--c5)", green: "var(--c7)", yellow: "var(--c6)", blue: "var(--c2)", magenta: "var(--c4)", cyan: "var(--c11)",
} as const;
/**
 * In dark, the app's own colors are softened for its icons, and whole grounds of them looked washed out beside a real
 * terminal. These are the same hues at full strength. Black is darker than the page, so that words on a color stand out.
 */
const DARK = {
  red: "#ff5858", green: "#82cb4d", yellow: "#ffb52e", blue: "#01a7ff", magenta: "#f850cc", cyan: "#2ad8f5",
} as const;
const DARK_BLACK = "#0d0f12";

/** The colors of the app as it is now. A canvas takes no variables, and the ones that let something through are laid over what is there. */
export function theme(): ITheme {
  const own = root();
  const pen = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d", { willReadFrequently: true })!;
  const probe = own.appendChild(document.createElement("i"));
  const over = (...all: string[]) => {
    for (const it of all) {
      probe.style.color = it;
      pen.fillStyle = getComputedStyle(probe).color;
      pen.fillRect(0, 0, 1, 1);
    }
    return `#${[...pen.getImageData(0, 0, 1, 1).data.slice(0, 3)].map((it) => it.toString(16).padStart(2, "0")).join("")}`;
  };
  /** What the owner's theme has for it, or else `or`. */
  const given = (name: string, or: string) => `var(--tm-${name},${or})`;
  const ground = [given("background", "var(--sheet)")];
  const mixed = (color: string, other: string, share: number) => over(...ground, `color-mix(in srgb,${color} ${share}%,${other})`);
  const [ink, dim] = [over(...ground, given("text", "var(--ink)")), over(...ground, "var(--dim)")];
  const isLight = own.classList.contains("light");
  const strong = isLight ? "#000" : "#fff";
  const colors = Object.entries(isLight ? LIGHT : DARK).flatMap(([name, from]) => [
    [name, over(...ground, given(name, from))],
    [`bright${name[0]!.toUpperCase()}${name.slice(1)}`, over(...ground, given(`bright-${name}`, `color-mix(in srgb,${given(name, from)} 80%,${strong})`))],
  ]);
  const now: ITheme = {
    ...Object.fromEntries(colors), background: over(...ground), foreground: ink, cursor: over(...ground, given("cursor", "var(--accent)")),
    selectionBackground: over(...ground, given("selection", "var(--sel)")), selectionForeground: ink,
    black: over(given("black", isLight ? ink : DARK_BLACK)), brightBlack: over(given("bright-black", dim)),
    white: over(given("white", isLight ? mixed("var(--dim)", "#fff", 45) : mixed("var(--ink)", "#000", 85))),
    brightWhite: over(given("bright-white", isLight ? mixed("var(--dim)", "#fff", 20) : "#ffffff")),
  };
  probe.remove();
  return now;
}
