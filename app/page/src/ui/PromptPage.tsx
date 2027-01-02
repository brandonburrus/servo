import { type CSSProperties, type ReactNode, type RefObject, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import type { Mention, Said } from "../model/mention";
import type { How } from "../model/names";
import { keyed } from "../model/system";
import { Field, type FieldHandle } from "./Field";
import { Icon, Line, Ui } from "./icons";
import type { Format } from "./page-format";

interface Tool { id: Format; name: string; key?: string; d: string; type: string; shows: ReactNode; why?: string }
const TOOLS: Tool[][] = [
  [
    { id: "strong", name: "Bold", key: "⌘B", d: "M5 8h4.700a2.700 2.700 0 0 1 0 5.400H5V2.600h4a2.700 2.700 0 0 1 0 5.400", type: "**must stay**", shows: <b>must stay</b> },
    { id: "emphasized", name: "Italic", key: "⌘I", d: "M12.500 2.700H7M9 13.300H3.500M9.900 2.700 6.100 13.300", type: "*only here*", shows: <i>only here</i> },
    { id: "underlined", name: "Underline", key: "⌘U", d: "M4.300 2.300v4.500a3.700 3.700 0 0 0 7.400 0V2.300M3.300 13.700h9.400", type: "<u>this one</u>", shows: <u>this one</u> },
    { id: "struck", name: "Strikethrough", key: "⇧⌘X", d: "M10.700 2.700H6.300A2.600 2.600 0 0 0 4.100 6.600M9.300 8a2.650 2.650 0 0 1 0 5.300H4M2.700 8h10.600", type: "~~not this~~", shows: <s>not this</s> },
  ],
  [
    { id: "code", name: "Code", key: "⌘E", d: "M10.67 12l4 -4l-4 -4M5.33 4l-4 4l4 4", type: "`take()`", shows: <code>take()</code>, why: "For names, so they are taken exactly as written." },
    { id: "link", name: "Link", d: "M6.700 8.700a3.330 3.330 0 0 0 5 .36l2-2a3.330 3.330 0 0 0-4.700-4.700L7.850 3.500M9.300 7.300a3.330 3.330 0 0 0-5-.36l-2 2a3.330 3.330 0 0 0 4.700 4.700l1.140-1.140", type: "[the RFC](https://…)", shows: <span className="mlk">the RFC</span>, why: "Or paste an address over chosen words." },
  ],
  [
    { id: "bullets", name: "Bulleted list", key: "⇧⌘8", d: "M6 3.700h8M6 8h8M6 12.300h8M2.500 3.700h.01M2.500 8h.01M2.500 12.300h.01", type: "- Refill on read", shows: <>•&ensp;Refill on read</> },
    { id: "numbers", name: "Numbered list", key: "⇧⌘7", d: "M7 3.700h7M7 8h7M7 12.300h7M2.300 2.700h1v3.600M2.300 6.300h2M4.300 13.300h-2c0-.7 1.900-1.400 1.900-2.300 0-.9-1.200-1.100-1.900-.4", type: "1. Write the test", shows: <>1.&ensp;Write the test</>, why: "For steps that have an order." },
    { id: "tasks", name: "Checklist", key: "⇧⌘9", d: "M8.67 3.33h5.33M8.67 8h5.33M8.67 12.67h5.33M2 11.33l1.33 1.33l2.67 -2.67M2.67 2.67h2.67a0.67 0.67 0 0 1 0.67 0.67v2.67a0.67 0.67 0 0 1 -0.67 0.67h-2.67a0.67 0.67 0 0 1 -0.67 -0.67v-2.67a0.67 0.67 0 0 1 0.67 -0.67", type: "- [ ] Make it pass", shows: <><span className="mbxb still" />&ensp;Make it pass</>, why: "For what has to be done by the end." },
  ],
  [
    { id: "quote", name: "Quote", d: "M2.300 3v10M6 4h8M6 8h8M6 12h5", type: "> It fails at night", shows: <span className="pq">It fails at night</span>, why: "For words of somebody else." },
    { id: "block", name: "Code block", d: "M6.300 6 4.300 8l2 2M9.700 6l2 2-2 2M3.330 2h9.330A1.330 1.330 0 0 1 14 3.330v9.330A1.330 1.330 0 0 1 12.670 14H3.330A1.330 1.330 0 0 1 2 12.670V3.330A1.330 1.330 0 0 1 3.330 2", type: "```rust", shows: <code>let left = 3;</code>, why: "For code and logs. The language after the marks gives it colors." },
    { id: "table", name: "Table", d: "M2 6h12M2 10h12M8 6v8M3.330 2h9.330A1.330 1.330 0 0 1 14 3.330v9.330A1.330 1.330 0 0 1 12.670 14H3.330A1.330 1.330 0 0 1 2 12.670V3.330A1.330 1.330 0 0 1 3.330 2", type: "| Option | Good | Bad |", shows: null, why: "For comparing things. Tab goes to the next cell." },
    { id: "rule", name: "Divider", d: "M2.500 8h11M5 3.700h6M5 12.300h6", type: "---", shows: null, why: "Keeps two parts of a message apart." },
  ],
];
const LINES: { id: Format; name: string; key: string; type: string }[] = [
  { id: "text", name: "Text", key: "⌥⌘0", type: "" }, { id: "h1", name: "Title", key: "⌥⌘1", type: "#" },
  { id: "h2", name: "Heading", key: "⌥⌘2", type: "##" }, { id: "h3", name: "Small heading", key: "⌥⌘3", type: "###" },
];
/** The layouts that are compared. */
type Layout = "page" | "grown" | "sheet";
const layoutNow = (): Layout => { const it = (window as { layout?: Layout }).layout; return it ?? "grown"; };
/** What has a button of its own where there is little room. The others are in the menu. */
const FEW = new Set<Format>(["strong", "emphasized", "underlined", "code", "bullets", "tasks"]);
const NARROW = "M14.500 1.500 9.500 6.500M9.500 2.500v4h4M1.500 14.500l5-5M2.500 9.500h4v4";

interface PageProps {
  from: RefObject<HTMLElement | null>; field: RefObject<FieldHandle | null>; close: () => void; send: () => void; attach: () => void;
  offered: ReactNode; attached: ReactNode; mic: ReactNode; isEmpty: boolean; way: string;
  text: string; named: (text: string) => Said[]; shows: (it: Element, mention: Mention) => boolean; open: (it: Mention) => void; pasted: (data: DataTransfer) => boolean;
  list: string | undefined; moved: (caret: number) => void; pressed: (event: KeyboardEvent) => boolean;
  change: (text: string, caret: number, how: How | "undone") => void;
}

/** The message on a page of its own, with every format as a button that says how it is typed. */
export function PromptPage(props: PageProps) {
  const own = useRef<HTMLDivElement>(null);
  const [layout] = useState(layoutNow);
  const placed = (): CSSProperties => {
    const all = document.querySelector(".sv")!.getBoundingClientRect();
    const field = props.from.current!.getBoundingClientRect();
    if (layout === "sheet") return {};
    if (layout === "grown") return { left: field.left - all.left, width: field.width, top: 56, bottom: all.bottom - field.bottom };
    const side = document.querySelector(".side")?.getBoundingClientRect();
    return { left: side && side.width > 60 && side.right > 60 ? side.right - all.left : 0, right: 0, top: 0, bottom: 0 };
  };
  const [place, setPlace] = useState(placed);
  // The side panel, the sidebar and the window can change while it is open, and the field moves with them.
  useLayoutEffect(() => {
    const watch = new ResizeObserver(() => setPlace(placed()));
    for (let it: Element | null = props.from.current; it && !it.matches(".sv"); it = it.parentElement) watch.observe(it);
    return () => watch.disconnect();
  }, []);
  const [on, setOn] = useState<Format[]>([]);
  const [isPlain, setPlain] = useState(false);
  const [isOpen, setOpen] = useState(false);
  const [tip, setTip] = useState<{ it: Tool; x: number } | null>(null);
  const wait = useRef(0);
  const shape = () => {
    const [a, b] = [props.from.current!.getBoundingClientRect(), own.current!.getBoundingClientRect()];
    return `inset(${a.top - b.top}px ${b.right - a.right}px ${b.bottom - a.bottom}px ${a.left - b.left}px round 24px)`;
  };
  const moves = (isIn: boolean) => {
    const all = [{ clipPath: shape(), opacity: 0.4 }, { opacity: 1, offset: 0.3 }, { clipPath: "inset(0 0 0 0 round 0px)", opacity: 1 }];
    const calm = matchMedia("(prefers-reduced-motion:reduce)").matches;
    return own.current!.animate(isIn ? all : all.map((it) => ({ ...it, ...(it.offset ? { offset: 0.7 } : {}) })).reverse(), { duration: calm ? 0 : isIn ? 260 : 180, easing: "cubic-bezier(.2,.8,.2,1)", fill: isIn ? "none" : "forwards" });
  };
  useLayoutEffect(() => {
    moves(true);
    props.field.current?.focus();
  }, []);
  // The list stands at the word that is typed, under it while there is room, so that what was just written stays in view.
  const [spot, setSpot] = useState<CSSProperties>({});
  useLayoutEffect(() => {
    if (!props.list) return;
    const box = own.current!.getBoundingClientRect();
    const caret = own.current!.querySelector(".ppbody .cm-cursor-primary")?.getBoundingClientRect();
    if (!caret) return;
    const left = Math.max(8, Math.min(caret.left - box.left - 24, box.width - Math.min(380, box.width - 16) - 8));
    setSpot(box.bottom - caret.bottom < 330 && caret.top - box.top > box.bottom - caret.bottom ? { left, bottom: box.bottom - caret.top + 6 } : { left, top: caret.bottom - box.top + 6 });
  }, [props.list]);
  const leave = () => void moves(false).finished.then(props.close);
  const format = (it: Format) => { setTip(null); setOpen(false); props.field.current!.format(it); };
  const style = LINES.find((it) => on.includes(it.id)) ?? LINES[0]!;
  const points = (it: Tool) => (event: { currentTarget: HTMLElement }) => {
    const at = event.currentTarget;
    clearTimeout(wait.current);
    wait.current = window.setTimeout(() => setTip({ it, x: at.offsetLeft + at.offsetWidth / 2 }), tip ? 0 : 320);
  };
  const leaves = () => { clearTimeout(wait.current); wait.current = window.setTimeout(() => setTip(null), 90); };
  const button = (it: Tool) => (
    <button key={it.id} type="button" data-of={it.id} className={`ib ppb ${on.includes(it.id) ? "on" : ""}`} aria-label={it.name} aria-pressed={on.includes(it.id)} onClick={() => format(it.id)} onMouseEnter={points(it)} onMouseLeave={leaves} onFocus={points(it)} onBlur={leaves}><Line d={it.d} /></button>
  );
  const isGrown = layout === "grown";
  const inRow = isGrown ? TOOLS.map((group) => group.filter((it) => FEW.has(it.id))).filter((it) => it.length) : TOOLS;
  const inMenu = isGrown ? TOOLS.flat().filter((it) => !FEW.has(it.id)) : [];
  const tools = (
    <div className="pptools" role="toolbar" aria-label="Formatting" onMouseDown={(event) => event.preventDefault()}>
      <span className="ppstyle">
        <button type="button" className={`ppst ${isOpen ? "on" : ""}`} aria-expanded={isOpen} aria-label={isGrown ? "More formatting" : `Kind of line: ${style.name}`} onClick={() => { setTip(null); setOpen(!isOpen); }}>{isGrown ? <span className="ppaa">Aa</span> : <span>{style.name}</span>}<Ui of="chevron-down" size={12} color="var(--dim)" /></button>
        {isOpen && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setOpen(false)} />}
        <div className={`glass pop ${isOpen ? "on" : ""}`} role="menu" inert={!isOpen}>
          {LINES.map((it) => <button key={it.id} type="button" role="menuitemradio" aria-checked={it === style} className="opt" onClick={() => format(it.id)}><span className={`pl-${it.id}`}>{it.name}</span><code>{it.type}</code><kbd>{keyed(it.key)}</kbd></button>)}
          {inMenu.length > 0 && <hr />}
          {inMenu.map((it) => <button key={it.id} type="button" role="menuitem" className="opt ppo" onClick={() => format(it.id)}><Line d={it.d} size={15} color="var(--dim)" /><span>{it.name}</span><code>{it.type}</code><kbd>{it.key ? keyed(it.key) : ""}</kbd></button>)}
        </div>
      </span>
      {inRow.map((group, n) => <span key={n} className="ppg">{group.map(button)}</span>)}
      {tip && (
        <div className="pptip" role="tooltip" style={{ left: tip.x }}>
          <div><b>{tip.it.name}</b>{tip.it.key && <kbd>{keyed(tip.it.key)}</kbd>}</div>
          {tip.it.why && <p>{tip.it.why}</p>}
          <div className="ppty"><span>Or type</span><code>{tip.it.type}</code></div>
          {tip.it.shows && <div className="ppty"><span>To get</span><span className="ppsh">{tip.it.shows}</span></div>}
        </div>
      )}
    </div>
  );
  const raw = <button type="button" className={`ib ppmd ${isPlain ? "on" : ""}`} aria-pressed={isPlain} aria-label="Show the text as it is sent" title="Show the text as it is sent" onClick={() => { setPlain(!isPlain); props.field.current?.focus(); }}><Line d="M2.670 3.700h10.660A1.330 1.330 0 0 1 14.670 5v6a1.330 1.330 0 0 1-1.340 1.300H2.670A1.330 1.330 0 0 1 1.330 11V5a1.330 1.330 0 0 1 1.340-1.300M4 10V6l1.700 2L7.400 6v4M11 6v4M9.400 8.500 11 10l1.600-1.500" /></button>;
  const shut = <button type="button" className="ib ppshut" aria-label="Make it small again" title={keyed("Make it small again  Esc")} onClick={leave}><Line d={NARROW} size={15} /></button>;
  const plus = <button type="button" className="ib rd" aria-label="Add a file or image" title="Add a file or image" onClick={props.attach}><Icon of="PLUS" /></button>;
  const sends = (
    <>{props.mic}<button type="button" className={`send ${props.isEmpty ? "quiet" : props.way}`} aria-label="Send" title={keyed("Send  ⌘↩")} aria-disabled={props.isEmpty} onClick={() => !props.isEmpty && void moves(false).finished.then(props.send)}><span className="i1"><Icon of="UP" /></span></button></>
  );
  const words = (
    <div className="ppbody" onMouseDown={(event) => { if ((event.target as Element).closest(".mdin,button")) return; event.preventDefault(); props.field.current?.focus(); }}>
      <div className="ppcol">
        <Field
          handle={props.field} text={props.text} hint="Write your message" named={props.named} shows={props.shows} open={props.open} pasted={props.pasted} list={props.list} moved={props.moved} change={props.change}
          page={{ told: (it) => setOn((was) => (was.join() === it.on.join() ? was : it.on)), isPlain }}
          press={(event) => {
            if (props.pressed(event)) { event.stopPropagation(); return true; }
            if (event.key !== "Enter" || !(event.metaKey || event.ctrlKey)) return false;
            if (!props.isEmpty) void moves(false).finished.then(props.send);
            return true;
          }}
        />
      </div>
    </div>
  );
  return createPortal(
    <>
      {layout === "sheet" && <div className="ppdim" onMouseDown={leave} />}
      <div
        ref={own} className={`ppage fbox l-${layout} ${isGrown ? "glass field" : ""} ${isPlain ? "plain" : ""}`} role="dialog" aria-label="Message" style={place}
        onKeyDown={(event) => { if (event.key === "Escape" && !event.defaultPrevented) { event.stopPropagation(); if (isOpen) setOpen(false); else leave(); } }}
      >
        {layout === "sheet" ? <div className="ppbar">{plus}{tools}{raw}<span className="ppgap" />{shut}{sends}</div> : shut}
        {words}
        <div className="ppoffer" style={spot}>{props.offered}</div>
        <div className="ppunder">{props.attached}</div>
        {layout !== "sheet" && <div className={`ppbar ${isGrown ? "" : "glass field"}`}>{plus}{tools}{raw}<span className="ppgap" />{sends}</div>}
      </div>
    </>,
    document.querySelector(".sv")!,
  );
}
