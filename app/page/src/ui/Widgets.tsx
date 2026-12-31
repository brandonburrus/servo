import type * as Servo from "servo-protocol";
import type { CSSProperties, KeyboardEvent } from "react";
import { useEffect } from "react";
import type { Conversation } from "../model/conversation";
import { useStore } from "../model/store";
import { type Bit, type Part, apart, bitsOf, saidOf } from "../model/widgets";
import { spelled } from "../model/seen";
import { sentence, told } from "../model/words";
import { Bar, Coming } from "./Coming";
import { Icon, Ui } from "./icons";

const TONES: Record<string, string> = {
  bright: "--ink", dim: "--dim", faint: "--dim", green: "--ok", red: "--bad", amber: "--need", blue: "--blue", cyan: "--c11",
};
const toned = (color: Servo.WidgetColor | null): CSSProperties =>
  color && TONES[color] ? { color: `var(${TONES[color]})`, ...(color === "faint" ? { opacity: 0.75 } : {}) } : {};

/** How wide a cell of a bar is, in points. */
const CELL = 7;

type Press = (does: Servo.WidgetPress) => void;

function PartView({ part, press, most }: { part: Part; press?: Press | undefined; most?: number | undefined }) {
  switch (part.is) {
    case "text": return <span style={toned(part.color)}>{part.text}</span>;
    case "bar": {
      const full = Math.round(part.full * 100);
      return (
        <span className="wgv" role="img" aria-label={`${full}%`} style={{ width: most ? `${(part.width / most) * 100}%` : part.width * CELL }}>
          <i style={{ width: `${part.full * 100}%`, background: `var(${TONES[part.color ?? "bright"] ?? "--ink"})` }} />
        </span>
      );
    }
    case "button":
      return press ? <button type="button" className="ch sml" onClick={() => press(part.does)}>{part.label}</button> : <span style={{ color: "var(--dim)" }}>{part.label}</span>;
  }
}

/** `most` is how many cells fill the whole width, where bars stand in a column. */
export function Bits({ bits, press, most }: { bits: Bit[]; press?: Press | undefined; most?: number }) {
  return bits.map((bit, n) => {
    // Texts that follow each other keep the spaces between them, and other things have some room.
    const groups: Part[][] = [];
    for (const part of bit.parts) {
      const last = groups.at(-1);
      if (last && part.is === "text" && last[0]!.is === "text") last.push(part);
      else groups.push([part]);
    }
    return (
      <span key={n} className={`wgi ${bit.icon === "live" ? "live" : ""}`} style={bit.icon === "live" ? {} : toned(bit.color)}>
        {bit.icon === "ok" ? <Icon of="CHECK" /> : bit.icon === "bad" ? <Icon of="CROSS" /> : bit.icon === "live" && <Ui of="circle-play" size={14} stroke={1.6} />}
        {groups.map((parts, m) => (parts[0]!.is === "text"
          ? <span key={m} className="wgw">{parts.map((part, i) => <PartView key={i} part={part} />)}</span>
          : <PartView key={m} part={parts[0]!} press={press} most={most} />))}
      </span>
    );
  });
}

/** A row as it was written, with the spaces that it has. */
export function Written({ row }: { row: Servo.WidgetPiece[] }) {
  return row.map((it, n) => (
    it.kind === "text" ? <span key={n} style={toned(it.color ?? null)}>{spelled(it.text)}</span>
    : it.kind === "bar" ? <PartView key={n} part={{ is: "bar", full: it.permille / 1000, width: it.width, color: it.color ?? null }} />
    : it.kind === "button" ? <span key={n} style={{ color: "var(--dim)" }}>{spelled(it.label)}</span> : null
  ));
}

/** The line of a widget, in glass, or as a sample of it. */
export function WidgetLine({ name, rows, side, isQuiet = false, press }: {
  name: string; rows: Servo.WidgetPiece[][]; side: "up1" | "dn1" | "wgs"; isQuiet?: boolean; press?: Press | undefined;
}) {
  const row = (it: Servo.WidgetPiece[], isFirst: boolean) => {
    const { bits, buttons } = apart(bitsOf(it, isFirst));
    return (
      <>
        <span className="wgt"><Bits bits={isQuiet ? bits.filter((one) => one.parts[0]?.is !== "button") : bits} press={press} /></span>
        {!isQuiet && buttons.length > 0 && <span className="wgbs">{buttons.map((one, n) => (
          <button key={n} type="button" className="ch sml" {...(press ? { onClick: () => press(one.does) } : { disabled: true })}>{one.label}</button>
        ))}</span>}
      </>
    );
  };
  const isMany = rows.length > 1;
  // What stands below each other in several rows begins at one place, as it does in a terminal.
  const columns = isMany ? Math.max(...rows.map((it) => apart(bitsOf(it)).bits.length)) : 0;
  return (
    <div
      className={`${side === "wgs" ? "" : "glass"} wgb ${side} ${isMany ? "many" : ""} ${isQuiet ? "wgq" : ""}`}
      role="group" aria-label={side === "wgs" ? `What ${name} shows` : `${name}, a widget`}
    >
      {isMany ? <div className="wgm" style={{ gridTemplateColumns: `repeat(${columns},minmax(0,max-content)) minmax(0,1fr) auto` }}>{rows.map((it, n) => <div key={n}>{row(it, n === 0)}</div>)}</div> : row(rows[0]!, true)}
      <span className="wgn">{name}</span>
    </div>
  );
}

/** The lines that stand in `places`. While a question is open they are quiet, so that nothing takes the eye from it. */
export function WidgetLines({ at, places, side, isQuiet }: { at: Conversation; places: Servo.WidgetPlace[]; side: "up1" | "dn1"; isQuiet: boolean }) {
  const widgets = useStore(at.widgets);
  return widgets.linesIn(...places).map((it) => (
    <WidgetLine key={it.name} name={it.name} rows={it.line!} side={side} isQuiet={isQuiet} press={(does) => widgets.press(it.name, does)} />
  ));
}

/** What widgets show beside the model. */
export function WidgetEntries({ at }: { at: Conversation }) {
  const widgets = useStore(at.widgets);
  return widgets.entries.map((it) => (
    <span key={it.name} className="wge" title={`${it.name}, a widget`}>
      <Bits bits={bitsOf(it.entry!, true)} press={(does) => widgets.press(it.name, does)} />
    </span>
  ));
}

/** The columns of a page: names take the room, bars a third of it, and numbers stand at the right. */
function columnsOf(rows: Bit[][]) {
  const count = Math.max(1, ...rows.map((it) => it.length));
  return Array.from({ length: count }, (_, n) => {
    const all = rows.flatMap((it) => it[n] ?? []);
    const isBars = all.length > 0 && all.every((it) => it.parts.every((part) => part.is === "bar"));
    const isNumbers = n > 0 && !isBars && all.every((it) => {
      const [first] = it.parts;
      return first?.is === "text" && /^\s*[-+−$€£<>~]?\d/u.test(first.text);
    });
    const most = Math.max(1, ...all.map((it) => it.parts.reduce((sum, part) => sum + (part.is === "bar" ? part.width : 0), 0)));
    return {
      cls: isBars ? "bars" : isNumbers ? "num" : "", most: isBars ? most : undefined,
      width: n === 0 && !isBars ? "minmax(0,1fr)" : isBars ? "minmax(60px,34%)" : isNumbers ? "minmax(76px,max-content)" : "minmax(0,max-content)",
    };
  });
}

/** The page of a widget, in the side panel. */
export function WidgetPage({ at, name }: { at: Conversation; name: string }) {
  const widgets = useStore(at.widgets);
  const version = widgets.pageOf(name)?.version;
  useEffect(() => widgets.read(name), [widgets, name, version]);
  const shown = widgets.shown(name);
  if (!shown)
    return (
      <Coming label="Reading the page" className="scroll wgpg">
        {[180, 240, 150, 210].map((width) => <div key={width} style={{ display: "flex", alignItems: "center", height: 38, padding: "0 10px" }}><Bar w={width} /></div>)}
      </Coming>
    );
  const { page, problem } = shown;
  if (!page) return <p className="wgno" role="alert">{problem ? told(problem) : "Nothing to show"}</p>;
  if (!page.rows.length) return <p className="wgno">{sentence(spelled(page.summary?.trim() || "Nothing to show"))}</p>;
  const chosen = widgets.rowOf(name)!;
  const rows = page.rows.map((it) => bitsOf(it.row));
  const columns = columnsOf(rows);
  const keys = (event: KeyboardEvent<HTMLElement>) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const next = page.rows[page.rows.indexOf(chosen) + by];
    if (!by || !next) return;
    event.preventDefault();
    widgets.pick(name, next.id);
    event.currentTarget.querySelectorAll<HTMLElement>(".wgf")[page.rows.indexOf(next)]?.focus();
  };
  const button = chosen.button?.kind === "button" ? chosen.button : null;
  return (
    <div className="scroll wgpg">
      {page.summary && <p className="wgh">{sentence(spelled(page.summary))}</p>}
      <div className="wgl" style={{ gridTemplateColumns: columns.map((it) => it.width).join(" ") }} onKeyDown={keys}>
        {page.rows.map((it, n) => (
          <button key={it.id} type="button" className={`row wgf ${it === chosen ? "on" : ""}`} aria-pressed={it === chosen} title={saidOf(it.row)} onClick={() => widgets.pick(name, it.id)}>
            {columns.map((column, m) => (
              <span key={m} className={`cut ${column.cls}`}>{rows[n]![m] && <Bits bits={[rows[n]![m]!]} {...(column.most ? { most: column.most } : {})} />}</span>
            ))}
          </button>
        ))}
      </div>
      {(!!chosen.detail?.length || button) && (
        <div className="paper wgx">
          {chosen.detail?.map((row, n) => <p key={n}><Written row={row} /></p>)}
          {button && <button type="button" className="ch sml" onClick={() => widgets.press(name, button.does)}>{sentence(spelled(button.label))}</button>}
        </div>
      )}
      <p className="wgh">{name}, a widget</p>
    </div>
  );
}
