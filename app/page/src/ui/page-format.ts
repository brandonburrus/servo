import { type EditorState, type Extension, Prec, type Range, StateField } from "@codemirror/state";
import { Decoration, type DecorationSet, EditorView, type ViewPlugin, WidgetType, keymap } from "@codemirror/view";
import type { Typed } from "../model/typed";
import type { Markdown } from "./markdown";

export type Format = "strong" | "emphasized" | "underlined" | "struck" | "code" | "link" | "bullets" | "numbers" | "tasks" | "quote" | "block" | "table" | "rule" | "text" | "h1" | "h2" | "h3";
/** What the caret stands in. */
export interface PageState { on: Format[] }

interface Table { from: number; to: number; rows: string[][] }
const cellsOf = (line: string) => line.trim().replace(/^\||\|$/g, "").split("|").map((it) => it.trim());
function tablesOf(state: EditorState): Table[] {
  const all: Table[] = [];
  const { doc } = state;
  let isCode = false;
  for (let n = 1; n < doc.lines; n += 1) {
    const line = doc.line(n);
    if (/^ {0,3}(```|~~~)/.test(line.text)) isCode = !isCode;
    if (isCode || !/^\s*\|.*\|\s*$/.test(line.text) || !/^\s*\|(\s*:?-+:?\s*\|)+\s*$/.test(doc.line(n + 1).text)) continue;
    const rows = [cellsOf(line.text)];
    let last = n + 1;
    while (last < doc.lines && /^\s*\|.*\|\s*$/.test(doc.line(last + 1).text)) rows.push(cellsOf(doc.line((last += 1)).text));
    all.push({ from: line.from, to: doc.line(last).to, rows: rows.map((it) => rows[0]!.map((_, c) => it[c] ?? "")) });
    n = last;
  }
  return all;
}
const written = (rows: string[][]) => {
  const wide = rows[0]!.map((_, c) => Math.max(3, ...rows.map((it) => it[c]!.length)));
  const line = (it: string[]) => `| ${it.map((cell, c) => cell.padEnd(wide[c]!)).join(" | ")} |`;
  return [line(rows[0]!), `|${wide.map((it) => "-".repeat(it + 2)).join("|")}|`, ...rows.slice(1).map(line)].join("\n");
};

/** A table that is filled in where it stands. Its text stays Markdown. */
class TableWidget extends WidgetType {
  constructor(readonly rows: string[][]) { super(); }
  override eq(it: TableWidget) { return JSON.stringify(it.rows) === JSON.stringify(this.rows); }
  private cells(dom: HTMLElement) { return [...dom.querySelectorAll("tr")].map((it) => [...it.children].map((one) => one.textContent!.replace(/[|\n]/g, " ").trim())); }
  override updateDOM(dom: HTMLElement) { return JSON.stringify(this.cells(dom)) === JSON.stringify(this.rows); }
  override toDOM(view: EditorView) {
    const dom = Object.assign(document.createElement("div"), { className: "ptable" });
    const table = dom.appendChild(document.createElement("table"));
    this.rows.forEach((row, r) => {
      const tr = table.insertRow();
      for (const text of row) {
        const cell = tr.appendChild(document.createElement(r ? "td" : "th"));
        cell.contentEditable = "plaintext-only";
        cell.textContent = text;
      }
    });
    const write = (rows: string[][], focus?: [number, number]) => {
      const from = view.posAtDOM(dom);
      const own = tablesOf(view.state).find((it) => it.from === from);
      if (!own) return;
      view.dispatch({ changes: { from: own.from, to: own.to, insert: written(rows) }, userEvent: "input" });
      if (focus) requestAnimationFrame(() => {
        const next = [...view.dom.querySelectorAll<HTMLElement>(".ptable")].find((it) => view.posAtDOM(it) === from);
        pick(next?.querySelectorAll("tr")[focus[0]]?.children[focus[1]] as HTMLElement);
      });
    };
    const pick = (cell: HTMLElement | undefined) => { if (cell) { cell.focus(); getSelection()!.selectAllChildren(cell); } };
    dom.addEventListener("input", () => write(this.cells(dom)));
    dom.addEventListener("keydown", (event) => {
      event.stopPropagation();
      if (event.key === "Escape") { event.preventDefault(); view.focus(); return; }
      if (event.key !== "Tab" && event.key !== "Enter") return;
      event.preventDefault();
      const all = [...dom.querySelectorAll<HTMLElement>("th,td")];
      const at = all.indexOf(event.target as HTMLElement);
      const width = this.rows[0]!.length;
      const to = at + (event.key === "Enter" ? width : event.shiftKey ? -1 : 1);
      if (to < all.length) pick(all[to]);
      else { const rows = this.cells(dom); write([...rows, rows[0]!.map(() => "")], [rows.length, event.key === "Enter" ? at % width : 0]); }
    });
    for (const [name, label] of [["row", "Add a row"], ["col", "Add a column"]] as const) {
      const it = dom.appendChild(Object.assign(document.createElement("button"), { type: "button", className: `padd ${name}`, title: label, ariaLabel: label }));
      it.innerHTML = '<svg width="12" height="12" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><path d="M8 3v10M3 8h10"/></svg>';
      it.addEventListener("click", () => {
        const rows = this.cells(dom);
        if (name === "row") write([...rows, rows[0]!.map(() => "")], [rows.length, 0]);
        else write(rows.map((one) => [...one, ""]), [0, rows[0]!.length]);
      });
    }
    return dom;
  }
  override ignoreEvent() { return true; }
}

const listOf = (text: string): Format => (/^\s*\d/.test(text) ? "numbers" : "bullets");

export function pageExtensions(styled: ViewPlugin<Markdown>, told: (it: PageState) => void): Extension {
  let view: EditorView | null = null;
  const draws = (state: EditorState): DecorationSet => {
    if (view?.plugin(styled)?.isPlain) return Decoration.none;
    return Decoration.set(tablesOf(state).map(({ from, to, rows }): Range<Decoration> => Decoration.replace({ widget: new TableWidget(rows), block: true }).range(from, to)));
  };
  const tables = StateField.define<DecorationSet>({
    create: draws, update: (_, it) => draws(it.state),
    provide: (it) => [EditorView.decorations.from(it), EditorView.atomicRanges.of((one) => one.state.field(it))],
  });
  const near = (own: EditorView) => {
    const { doc, selection: { main } } = own.state;
    const { begins, parts } = own.plugin(styled)!;
    const on = new Set<Format>();
    for (const it of parts) {
      const isIn = it.from <= main.from && it.to >= main.to;
      if (isIn && ["strong", "emphasized", "underlined", "struck", "code", "link"].includes(it.kind)) on.add(it.kind as Format);
      if ((it.kind === "block" || it.kind === "fence") && isIn) on.add("block");
      if (it.kind === "heading" && isIn) on.add(`h${Math.min(3, it.level!)}` as Format);
    }
    const line = doc.lineAt(main.head);
    const begin = begins.find((it) => it.from === line.from);
    if (begin?.kind === "task") on.add("tasks");
    if (begin?.kind === "item") on.add(listOf(line.text));
    if (begin?.kind === "quote") on.add("quote");
    return [...on];
  };
  const lines = (own: EditorView, kind: Format) => {
    const { doc, selection: { main } } = own.state;
    const { begins } = own.plugin(styled)!;
    const [first, last] = [doc.lineAt(main.from).number, doc.lineAt(main.to).number];
    const all = Array.from({ length: last - first + 1 }, (_, n) => doc.line(first + n)).filter((it) => first === last || it.text.trim());
    const beginOf = (from: number) => begins.find((it) => it.from === from);
    const is = (line: { from: number; text: string }) => {
      const it: Typed["kind"] | undefined = beginOf(line.from)?.kind;
      return it === "task" ? "tasks" : it === "item" ? listOf(line.text) : it === "quote" ? "quote" : it === "heading" ? `h${/#+/.exec(line.text)![0].length}` : "text";
    };
    const isOff = all.every((it) => is(it) === kind);
    const marks: Partial<Record<Format, string>> = { bullets: "- ", tasks: "- [ ] ", quote: "> ", h1: "# ", h2: "## ", h3: "### " };
    own.dispatch({
      changes: all.map((it, n) => ({ from: it.from, to: beginOf(it.from)?.to ?? it.from, insert: isOff ? "" : kind === "numbers" ? `${n + 1}. ` : (marks[kind] ?? "") })), userEvent: "input",
    });
    if (main.empty) own.dispatch({ selection: { anchor: own.state.doc.line(first).to - (doc.line(first).to - Math.max(main.head, beginOf(doc.line(first).from)?.to ?? 0)) } });
  };
  const puts = (own: EditorView, before: string, inside: string, after: string, isChosen = false) => {
    const { doc, selection: { main } } = own.state;
    const line = doc.lineAt(main.from);
    const lead = main.from > line.from ? "\n" : "";
    const tail = main.to < doc.lineAt(main.to).to || main.to === doc.length ? "\n" : "";
    const at = main.from + lead.length + before.length;
    own.dispatch({ changes: { from: main.from, to: main.to, insert: lead + before + inside + after + tail }, selection: isChosen ? { anchor: at, head: at + inside.length } : { anchor: at + inside.length }, scrollIntoView: true, userEvent: "input" });
  };
  const format = (own: EditorView, it: Format): boolean => {
    const { state } = own;
    const { main } = state.selection;
    const said = state.sliceDoc(main.from, main.to);
    if (it === "link") own.dispatch({ changes: { from: main.from, to: main.to, insert: `[${said}]()` }, selection: { anchor: main.from + 1 + (said ? said.length + 2 : 0) }, userEvent: "input" });
    else if (it === "block") puts(own, "```\n", said, "\n```");
    else if (it === "rule") { puts(own, "---\n", "", ""); }
    else if (it === "table") {
      puts(own, "", "", `${written([["Option", "Good", "Bad"], ["", "", ""], ["", "", ""]])}\n`);
      requestAnimationFrame(() => {
        const all = [...own.dom.querySelectorAll<HTMLElement>(".ptable")];
        const mine = all.find((one) => own.posAtDOM(one) >= main.from) ?? all.at(-1);
        mine?.querySelector<HTMLElement>("td")?.focus();
      });
    } else if (["bullets", "numbers", "tasks", "quote", "text", "h1", "h2", "h3"].includes(it)) lines(own, it);
    else return false;
    return true;
  };
  const key = (name: string, it: Format) => ({ key: name, run: (own: EditorView) => format(own, it) });
  return [
    tables,
    EditorView.domEventHandlers({ format: (event: Event, own: EditorView) => { const it = (event as CustomEvent<Format>).detail; if (!format(own, it)) return false; if (it !== "table") own.focus(); return true; } } as never),
    Prec.high(keymap.of([key("Mod-Alt-0", "text"), key("Mod-Alt-1", "h1"), key("Mod-Alt-2", "h2"), key("Mod-Alt-3", "h3"), key("Mod-Shift-7", "numbers"), key("Mod-Shift-8", "bullets"), key("Mod-Shift-9", "tasks")])),
    EditorView.updateListener.of((it) => {
      if (!view) { view = it.view; }
      told({ on: near(it.view) });
    }),
  ];
}
