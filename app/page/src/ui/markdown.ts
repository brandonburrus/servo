import { type Extension, type Range, StateEffect } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, ViewPlugin, type ViewUpdate, WidgetType } from "@codemirror/view";
import { type Colored, colored } from "../model/colors";
import type { Said } from "../model/mention";
import { type Typed, partsOf } from "../model/typed";
import { AGENT_CLASSES, calledClass, mentionNode } from "./Mention";

/** What is named has to be looked at again. */
export const renamed = StateEffect.define<null>();
const released = StateEffect.define<null>();

/** What the spelling of words is not looked for in: code, and the names of files and commands. */
const UNSPELLED = { attributes: { spellcheck: "false" } };
const PROSE = ["mu", "mb", "mi", "ms", "mlk"];
const SPANS: Partial<Record<Typed["kind"], Decoration>> = Object.fromEntries(Object.entries({
  underlined: "mu", strong: "mb", emphasized: "mi", struck: "ms", code: "mc", link: "mlk", command: "cmd2", bang: "bang", shell: "mcode",
}).map(([kind, name]) => [kind, Decoration.mark({ class: name, ...(PROSE.includes(name) ? {} : UNSPELLED) })]));
const MARK = Decoration.mark({ class: "mk2" });
const [NAME, PAGE] = ["at", "at onpage"].map((it) => Decoration.mark({ class: it, ...UNSPELLED })) as [Decoration, Decoration];
const CALLED = Object.fromEntries(["cmd2", ...Object.values(AGENT_CLASSES)].map((it) => [it, Decoration.mark({ class: it, ...UNSPELLED })]));
const inks = new Map<string, Decoration>();
const ink = (color: string) => {
  let it = inks.get(color);
  if (!it) inks.set(color, (it = Decoration.mark({ attributes: { style: `color:var(${color})${color === "--kk" ? ";font-style:italic" : ""}` } })));
  return it;
};

const made = (name: string, text = "") => Object.assign(document.createElement("span"), { className: name, textContent: text });

/** A mark that is not seen, with what stands in its place. Its own text stays in the page, as all that is typed does. */
class Folded extends WidgetType {
  constructor(private readonly text: string, private readonly name = "", private readonly shown = "") {
    super();
  }
  override eq(it: Folded) {
    return it.text === this.text && it.name === this.name && it.shown === this.shown;
  }
  override toDOM() {
    const it = made(`mfd ${this.name}`);
    it.append(made("hid", this.text));
    if (this.shown) it.dataset.says = this.shown;
    return it;
  }
  override ignoreEvent() {
    return false;
  }
}

class Box extends WidgetType {
  constructor(private readonly text: string, private readonly isDone: boolean) {
    super();
  }
  override eq(it: Box) {
    return it.text === this.text && it.isDone === this.isDone;
  }
  override toDOM() {
    const it = made("mfd mbx");
    const box = made("mbxb");
    box.setAttribute("role", "checkbox");
    box.ariaChecked = String(this.isDone);
    box.ariaLabel = "Done";
    it.append(made("hid", this.text), box);
    return it;
  }
  override ignoreEvent() {
    return false;
  }
}

/** What each mention in the page says. */
export const mentions = new WeakMap<Element, Said>();

class Named extends WidgetType {
  constructor(private readonly text: string, private readonly said: Said) {
    super();
  }
  override eq(it: Named) {
    return it.text === this.text && it.said.mention!.name === this.said.mention!.name && it.said.mention!.tip === this.said.mention!.tip && it.said.mention!.held?.id === this.said.mention!.held?.id;
  }
  override toDOM() {
    const it = mentionNode(this.text, this.said, this.said.mention!);
    mentions.set(it, this.said);
    return it;
  }
  override ignoreEvent() {
    return false;
  }
}


/** The text as it will look. A mark is seen only while the caret is at what it styles. */
export class Markdown {
  decorations: DecorationSet = Decoration.none;
  /** What the caret goes around. */
  whole: DecorationSet = Decoration.none;
  /** What begins each line that begins with something. */
  begins: { from: number; to: number; kind: Typed["kind"] }[] = [];
  parts: Typed[] = [];
  /** Every mark is seen, as it is sent. */
  isPlain = false;
  names: Said[] = [];
  /** Where the caret was before something was selected or the pointer went down, since marks that come would move the text under it. */
  private near = -1;
  private isDown = false;
  /** The colors of each block of code, which stay while something else is typed. */
  private colors = new Map<string, Colored[][]>();

  constructor(private readonly view: EditorView, private readonly named: (text: string) => Said[]) {
    this.read(view.state.doc.toString());
  }

  update(update: ViewUpdate) {
    const { state, docChanged, selectionSet, focusChanged, transactions, changes } = update;
    const isRenamed = transactions.some((it) => it.effects.some((one) => one.is(renamed) || one.is(released)));
    if (!docChanged && !selectionSet && !focusChanged && !isRenamed) return;
    const { main } = state.selection;
    if (docChanged && this.near >= 0) this.near = changes.mapPos(this.near, 1);
    if (!this.view.hasFocus) this.near = -1;
    else if (!this.isDown && main.empty) this.near = main.head;
    this.read(state.doc.toString());
  }

  down() {
    if (this.isDown) return;
    this.isDown = true;
    window.addEventListener("mouseup", () => {
      this.isDown = false;
      // The editor takes the click first.
      setTimeout(() => this.view.dom.isConnected && this.view.dispatch({ effects: released.of(null) }));
    }, { once: true });
  }

  /** The mentions of `text` that are drawn as one. What is typed at the end of a line is still its words, unless it was a mention before. */
  private settled(text: string): Said[] {
    const { main } = this.view.state.selection;
    const at = main.empty ? main.head : -1;
    const before = new Set(this.names.flatMap((it) => (it.mention ? [it.path] : [])));
    return this.named(text).map((it) => {
      const end = it.end ?? it.to;
      const isTyped = at >= it.to && at <= end && /^(\n|$)/.test(text.slice(end)) && !before.has(it.path);
      return isTyped ? { ...it, mention: undefined } : it;
    });
  }

  private read(text: string) {
    const { doc, selection: { main } } = this.view.state;
    this.names = this.settled(text);
    this.parts = partsOf(text, main.empty ? main.head : undefined);
    this.begins = [];
    const colors = new Map<string, Colored[][]>();
    const all: Range<Decoration>[] = [];
    const whole: Range<Decoration>[] = [];
    const isNear = (from: number, to: number) => this.isPlain || this.near >= from && this.near <= to;
    const isNamed = (from: number, to: number) => this.names.some((it) => it.mention && it.from < to && it.to > from);
    const lineClass = (from: number, name: string, style = "") => all.push(Decoration.line({ attributes: { class: name, ...(style ? { style } : {}), ...(/^cl /.test(name) ? { spellcheck: "false" } : {}) } }).range(from));
    for (const [n, it] of this.parts.entries()) {
      const { from, to, kind, level = 0 } = it;
      const said = text.slice(from, to);
      const edge = it.edge === "both" ? "cfirst clast" : it.edge === "first" ? "cfirst" : it.edge === "last" ? "clast" : "";
      switch (kind) {
        case "heading":
          lineClass(from, `mh h${level}`);
          break;
        case "quote":
          lineClass(from, "mq");
          break;
        case "item":
        case "task":
          if (!this.isPlain) lineClass(from, `ml${it.isDone ? " done" : ""}`, `--in:${level}`);
          break;
        case "rule":
          if (isNear(from, to)) all.push(MARK.range(from, to));
          else all.push(Decoration.replace({ widget: new Folded(said, "mhr") }).range(from, to));
          break;
        case "fence": {
          const isOn = isNear(from, to);
          lineClass(from, `cl cfence ${edge} ${isOn ? "on" : ""}`);
          if (isOn) all.push(MARK.range(from, to));
          else all.push(Decoration.replace({ widget: new Folded(said, "mln", it.language ?? "") }).range(from, to));
          if (it.edge === "last") break;
          const lines = this.parts.slice(n + 1);
          const end = lines.findIndex((one) => one.kind !== "block");
          const own = end < 0 ? lines : lines.slice(0, end);
          if (!own.length) break;
          const code = text.slice(own[0]!.from, own.at(-1)!.to);
          const key = `${it.language} ${code}`;
          const lit = this.colors.get(key) ?? colored(code, it.language);
          colors.set(key, lit);
          lit.forEach((parts, n) => {
            let at = own[n]?.from ?? Infinity;
            for (const { text, color } of parts) {
              if (color && text && at < Infinity) all.push(ink(color).range(at, at + text.length));
              at += text.length;
            }
          });
          break;
        }
        case "block":
          lineClass(from, `cl ${edge}`);
          break;
        case "mark": {
          if (from === to) break;
          // What begins a line has its own shape, and the caret is never in it.
          if (it.near![0] < 0 && this.isPlain) {
            all.push(MARK.range(from, to));
            this.begins.push({ from, to, kind: this.parts[n - 1]!.kind });
          } else if (it.near![0] < 0) {
            const of = this.parts[n - 1]!;
            const widget = of.kind === "task" ? new Box(said, !!of.isDone)
              : of.kind === "item" ? new Folded(said, "mbu", /\d/.test(said) ? said.trim() : "•")
              : new Folded(said);
            const one = Decoration.replace({ widget }).range(from, to);
            this.begins.push({ from, to, kind: of.kind });
            all.push(one);
            whole.push(one);
          } else if (isNear(...it.near!) || isNamed(from, to)) all.push(MARK.range(from, to));
          else all.push(Decoration.replace({ widget: new Folded(said) }).range(from, to));
          break;
        }
        default:
          if (from < to) all.push(SPANS[kind]!.range(from, to));
      }
    }
    this.colors = colors;
    for (const it of this.names) {
      if (!it.mention) {
        all.push((it.isMark ? PAGE : it.called ? CALLED[calledClass(it.called)]! : NAME).range(it.from, it.to));
        continue;
      }
      const one = Decoration.replace({ widget: new Named(text.slice(it.from, it.to), it) }).range(it.from, it.to);
      all.push(one);
      whole.push(one);
    }
    this.decorations = Decoration.set(all.filter((it) => it.to <= doc.length), true);
    this.whole = Decoration.set(whole, true);
  }

  /** The mention that ends, or begins, at `at`. */
  beside(at: number, side: "from" | "to") {
    return this.names.find((it) => it.mention && it[side] === at);
  }
}

export const markdown = (named: (text: string) => Said[]) => ViewPlugin.define((view) => new Markdown(view, named), {
  decorations: (it) => it.decorations,
  provide: (it): Extension => EditorView.atomicRanges.of((view) => view.plugin(it)?.whole ?? Decoration.none),
});
