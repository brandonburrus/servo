import { type CSSProperties, Fragment, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import guides from "../design/guides.json";
import ui from "../design/ui.json";
import type { Lead } from "../model/began";
import { type Called, type Mention, type Said, aroundLabel, piecesOf } from "../model/mention";
import { type Colored, colored, inked } from "../model/colors";
import { spelled } from "../model/seen";
import { Store, useStore } from "../model/store";
import { cellsIn, tablesIn } from "../model/tables";
import { type Typed, partsOf } from "../model/typed";
import { LeadText } from "./Began";
import { iconUrlsOf } from "./FileIcon";
import { Line, Ui } from "./icons";
import { tips as cards } from "./LinkCard";
import { PullsNear } from "./PullLinks";
import { showsCalled, showsMention } from "./MentionCards";
import { Link, Plain } from "./Rich";

/** Longer names may go on in the next line. */
const LONG = 40;

/** Where the pointer is on a mention, whose path stands over it. */
class Tips extends Store {
  over: { it: Element; text: string } | null = null;
  show(it: Element, text: string) {
    if (this.over?.it === it) return;
    this.over = { it, text };
    this.changed();
  }
  hide() {
    if (!this.over) return;
    this.over = null;
    this.changed();
  }
}
export const tips = new Tips();

export function Tip() {
  const { over } = useStore(tips);
  const own = useRef<HTMLSpanElement>(null);
  const [at, setAt] = useState<CSSProperties>({});
  useLayoutEffect(() => {
    if (!over) return;
    const root = own.current!.offsetParent!;
    const [box, name] = [root.getBoundingClientRect(), over.it.getBoundingClientRect()];
    const left = Math.min(name.left - box.left - 9, box.width - own.current!.offsetWidth - 8);
    setAt({ left: Math.max(8, left), top: name.top - box.top - 7 });
    window.addEventListener("scroll", hide, true);
    return () => window.removeEventListener("scroll", hide, true);
  }, [over]);
  return over && createPortal(<span ref={own} className="ftip" role="tooltip" style={at}>{spelled(over.text)}</span>, document.querySelector(".sv")!);
}
const hide = () => tips.hide();

/** What is no file has an icon of its own. */
const drawnOf = (it: Mention) => (it.isFolder ? "folder" : it.isTerminal ? "terminal" : null);
const classOf = (it: Mention) => `at fm${drawnOf(it) || it.ref ? " fd" : ""}${it.ref ? " fref" : ""}${it.ref?.session ? " fses" : ""}`;
export function iconsOf(it: Mention): [name: string, value: string][] {
  if (drawnOf(it) || it.ref) return [];
  const { dark, light } = iconUrlsOf(it.path ?? it.name);
  return [["--fi", dark], ["--fl", light]].map(([name, url]) => [name!, `url(${JSON.stringify(new URL(url!, document.baseURI).href)})`]);
}

/** What an agent and a skill are drawn with. */
const CALLED = { agent: ui.bot, skill: guides["scroll-text"] };

/** An agent has the color that it has in the terminal, where two programs have one of their own. */
export const AGENT_CLASSES = { agent: "agt", "claude-code": "agt-cl", codex: "agt-cx" } as const;
export const calledClass = ({ is, of }: NonNullable<Said["called"]>) => (is === "skill" ? "cmd2" : AGENT_CLASSES[of as keyof typeof AGENT_CLASSES] ?? "agt");

function drawing(path: string): Element {
  const make = (name: string, all: Record<string, string>) => {
    const it = document.createElementNS("http://www.w3.org/2000/svg", name);
    for (const [key, value] of Object.entries(all)) it.setAttribute(key, value);
    return it;
  };
  const it = make("svg", { viewBox: "0 0 16 16", fill: "none", stroke: "currentColor", "stroke-width": "1.5", "stroke-linejoin": "round", "aria-hidden": "true" });
  it.append(make("path", { d: path }));
  return it;
}

/** A mention in the message field, with all of its text. */
export function mentionNode(text: string, name: Said, mention: Mention): HTMLElement {
  const it = document.createElement("span");
  it.contentEditable = "false";
  if (mention.called) {
    it.className = `stk ${calledClass(name.called!)}`;
    const own = Object.assign(document.createElement("span"), { className: "mfd sycn" });
    own.dataset.says = mention.name;
    own.append(Object.assign(document.createElement("span"), { className: "hid", textContent: text }));
    it.append(drawing(CALLED[mention.called.is]), own);
    return it;
  }
  it.className = classOf(mention);
  for (const [key, value] of iconsOf(mention)) it.style.setProperty(key, value);
  if (text.length > LONG && !mention.ref) it.style.whiteSpace = "normal";
  if (mention.ref) {
    const { path, color, label } = mention.ref;
    const icon = drawing(path) as SVGElement;
    icon.style.color = color;
    const hidden = (text: string) => Object.assign(document.createElement("i"), { className: "hid", textContent: text });
    const around = aroundLabel(text, label);
    it.append(icon, hidden(around?.[0] ?? text), around ? label : "", hidden(around?.[1] ?? ""));
    if (!around) it.dataset.says = label;
    return it;
  }
  const icon = drawnOf(mention);
  if (icon) it.append(drawing(ui[icon]));
  for (const piece of piecesOf(text, name)) {
    if (!piece.isHidden) it.append(piece.text);
    else it.append(Object.assign(document.createElement("i"), { className: "hid", textContent: piece.text }));
  }
  return it;
}

const CLASSES: Partial<Record<Typed["kind"], string>> = { underlined: "mu", strong: "mb", emphasized: "mi", struck: "ms", code: "mc", command: "" };

/** A mark that is not seen. It stays in the text, so that what is copied and found is what was sent. */
const Fold = ({ text, name = "", says }: { text: string; name?: string; says?: string | undefined }) =>
  <span className={`mfd ${name}`} data-says={says}><span className="hid">{spelled(text)}</span></span>;

/**
 * What was said as the message field shows it, with the files that it names, and the command that it may begin with. On one
 * line of its own (`isLine`), only its words have a style.
 */
export function SaidText({ text, names, open, lead = null, size = 16, isLine = false }: {
  text: string; names: Said[]; open: (it: Mention) => void; lead?: Lead | null; size?: number; isLine?: boolean;
}) {
  const parts = useMemo(() => (lead ? partsOf(text).filter((it) => it.to > lead.length) : partsOf(text)), [text, lead?.length]);
  const from = lead?.length ?? 0;
  const head = lead && <LeadText lead={lead} text={text} size={size} />;
  const words = (from: number, to: number) => <Words text={text} from={from} to={to} parts={parts} names={names} open={open} />;
  const tables = useMemo(() => (isLine ? [] : tablesIn(text).filter((it) => it.from >= from)), [text, isLine, from]);
  if (isLine || (!tables.length && !parts.some((it) => LINES.has(it.kind)))) return <>{head}{words(from, text.length)}</>;
  let at = 0;
  let code: Colored[][] = [];
  const lineOf = (line: string, n: number) => {
    const start = at;
    const end = start + line.length;
    at = end + 1;
    const index = parts.findIndex((it) => it.from === start && LINES.has(it.kind));
    const it = parts[index];
    const begin = index >= 0 && parts[index + 1]?.near?.[0] === -1 ? parts[index + 1]! : null;
    const mark = begin ? text.slice(begin.from, begin.to) : "";
    const edge = it?.edge ? { first: "cfirst", last: "clast", both: "cfirst clast" }[it.edge] : "";
    switch (it?.kind) {
      case "heading": return <span key={n} data-line="" className={`mh h${it.level}`}><Fold text={mark} />{words(begin!.to, end)}</span>;
      case "quote": return <span key={n} data-line="" className="mq"><Fold text={mark} />{words(begin!.to, end)}</span>;
      case "item": return <span key={n} data-line="" className="ml" style={{ "--in": it.level } as CSSProperties}><Fold text={mark} name="mbu" says={/\d/.test(mark) ? mark.trim() : "•"} />{words(begin!.to, end)}</span>;
      case "task": return (
        <span key={n} data-line="" className={`ml ${it.isDone ? "done" : ""}`} style={{ "--in": it.level } as CSSProperties}>
          <span className="mfd mbx"><span className="hid">{mark}</span><span className="mbxb still" role="img" aria-label={it.isDone ? "Done" : "Not done"} aria-checked={it.isDone} /></span>{words(begin!.to, end)}
        </span>
      );
      case "rule": return <span key={n} data-line=""><Fold text={line} name="mhr" /></span>;
      case "fence": {
        if (it.edge !== "last") {
          const own = parts.slice(index + 1);
          const last = own.findIndex((one) => one.kind !== "block");
          const lines = last < 0 ? own : own.slice(0, last);
          code = lines.length ? colored(text.slice(lines[0]!.from, lines.at(-1)!.to), it.language) : [];
        }
        return <span key={n} data-line="" className={`cl cfence ${edge}`}><Fold text={line} name="mln" says={it.language || undefined} /></span>;
      }
      case "block": return (
        <span key={n} data-line="" className={`cl ${edge}`}>
          {code.shift()?.map((one, n) => <span key={n} style={inked(one.color)}>{spelled(one.text)}</span>)}
          {!line && <br />}
        </span>
      );
      default: return <span key={n} data-line="">{start < from ? head : null}{words(Math.max(start, from), end)}{!line && <br />}</span>;
    }
  };
  const rowOf = (line: string, n: number, count: number) => {
    const start = at;
    at += line.length + 1;
    const cells = cellsIn(line).slice(0, count);
    return (
      <span key={n} data-line="" className={`mtr ${n === 1 ? "mtu" : ""}`} role={n === 1 ? "none" : "row"}>
        {n === 1 ? <span><Fold text={line} /></span> : cells.map((it, c) => (
          <span key={c} role={n ? "cell" : "columnheader"}>
            <Fold text={line.slice(c ? cells[c - 1]!.to : 0, it.from)} />{words(start + it.from, start + it.to)}{c === cells.length - 1 && <Fold text={line.slice(it.to)} />}
          </span>
        ))}
      </span>
    );
  };
  const all = [];
  const lines = text.split("\n");
  for (let n = 0; n < lines.length; n += 1) {
    const table = tables.find((it) => it.from === at);
    if (!table) {
      all.push(lineOf(lines[n]!, n));
      continue;
    }
    const own = text.slice(table.from, table.to).split("\n");
    all.push(<span key={n} className="mtb" role="table">{own.map((it, row) => rowOf(it, row, table.rows[0]!.length))}</span>);
    n += own.length - 1;
  }
  return all;
}
const LINES = new Set<Typed["kind"]>(["heading", "quote", "item", "task", "rule", "fence", "block"]);

/** The words between `from` and `to` with their styles. */
function Words({ text, from, to, parts, names, open }: { text: string; from: number; to: number; parts: Typed[]; names: Said[]; open: (it: Mention) => void }) {
  // An address of a pull request is read with what is before it.
  const own = parts.filter((it) => !LINES.has(it.kind) && it.kind !== "command" && it.from >= from && it.to <= to && !(it.kind === "link" && text.slice(it.from, it.to).includes("/pull/")));
  const said = names.filter((it) => it.from >= from && it.to <= to);
  const cuts = [...new Set([from, to, ...[...own, ...said].flatMap((it) => [it.from, it.to])])]
    .filter((at) => !said.some((it) => it.from < at && it.to > at)).sort((a, b) => a - b);
  return cuts.slice(0, -1).map((start, n) => {
    const end = cuts[n + 1]!;
    const words = text.slice(start, end);
    const around = own.filter((it) => it.from <= start && it.to >= end);
    const name = said.find((it) => it.from === start);
    const style = around.map((it) => CLASSES[it.kind]).filter(Boolean).join(" ");
    if (!name && around.some((it) => it.kind === "mark")) return <Fold key={start} text={words} />;
    const link = around.find((it) => it.kind === "link");
    const to = link && (/^\]\((.+)\)$/.exec(text.slice(link.to, own.find((it) => it.kind === "mark" && it.from === link.to)?.to ?? link.to))?.[1] ?? text.slice(link.from, link.to));
    const shown = name?.mention ? <Named text={words} name={name} mention={name.mention} open={open} />
      : name?.called ? <CalledName text={words} called={name.called} />
      : name ? <span className={name.isMark ? "at onpage" : "at"}>{spelled(words)}</span>
      : around.some((it) => it.kind === "code") ? spelled(words) : <Plain text={words} />;
    const linked = to ? <Link to={to} text={words}>{shown}</Link> : shown;
    return style ? <span key={start} className={style}>{linked}</span> : <Fragment key={start}>{linked}</Fragment>;
  });
}

function CalledName({ text, called }: { text: string; called: Called }) {
  const near = useContext(PullsNear);
  useEffect(() => () => cards.leaves(called), [called]);
  return (
    <span
      className={`stk ${calledClass(called)}`} title={near ? "" : spelled(text)}
      onMouseEnter={(event) => near && showsCalled(event.currentTarget, called, near.at)} onMouseLeave={cards.leave}
    >
      <Line d={CALLED[called.is]} size={16} /><Fold text={text} name="sycn" says={called.name} />
    </span>
  );
}

function Named({ text, name, mention, open }: { text: string; name: Said; mention: Mention; open: (it: Mention) => void }) {
  useEffect(() => () => {
    hide();
    cards.leaves(mention);
  }, [mention]);
  const icon = drawnOf(mention);
  const { ref } = mention;
  const around = ref && aroundLabel(text, ref.label);
  const near = useContext(PullsNear);
  const press = () => {
    hide();
    cards.hide();
    open(mention);
  };
  return (
    <span
      className={classOf(mention)} data-says={ref && !around ? spelled(ref.label) : undefined} role="button" tabIndex={0} title=""
      style={{ ...Object.fromEntries(iconsOf(mention)), ...(text.length > LONG && !ref ? { whiteSpace: "normal" } : {}) } as CSSProperties}
      onMouseEnter={(event) => { if (!near || !showsMention(event.currentTarget, mention, near.at)) tips.show(event.currentTarget, mention.tip); }}
      onMouseLeave={() => { hide(); cards.leave(); }}
      onClick={press}
      onKeyDown={(event) => {
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        press();
      }}
    >
      {icon && <Ui of={icon} />}
      {ref ? <><Line d={ref.path} size={16} color={ref.color} /><i className="hid">{spelled(around?.[0] ?? text)}</i>{around && spelled(ref.label)}<i className="hid">{spelled(around?.[1] ?? "")}</i></> : piecesOf(text, name).map((it, n) => (it.isHidden ? <i key={n} className="hid">{spelled(it.text)}</i> : <Fragment key={n}>{spelled(it.text)}</Fragment>))}
    </span>
  );
}
