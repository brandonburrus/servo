import { type ReactNode, type RefObject, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Bytes, sized } from "../model/bytes";
import type { Conversation } from "../model/conversation";
import type { Spot } from "../model/files";
import { spelled } from "../model/seen";
import { type Change, type Row, type Sheet, changesIn, numbersIn, seen, sheetOf } from "../model/values";
import { csvOf } from "../model/spoken";
import { Database, type Table as Kept } from "../model/sqlite";
import { ComingRows, ComingText } from "./Coming";
import { Icon, Ui } from "./icons";
import { Beside, PickedBar } from "./PickedBar";
import { useSpot } from "./spot";
import { useRead } from "./useBytes";
import { Foot } from "./ZoomBox";

/** The height of a row, in points, as `views.css` has it. */
const HIGH = 30;
/** So many rows are drawn beyond those in view. */
const MORE = 12;

/** How wide each column is, by the first values in it, so that none moves while the rows scroll. */
const widthsOf = (head: string[], rows: { cells: readonly string[] }[]): number[] =>
  head.map((name, n) => Math.round(Math.min(280, Math.max(64, 26 + 7.4 * rows.slice(0, 200).reduce((most, it) => Math.max(most, (it.cells[n] ?? "").length), name.length + 2)))));
/** The width of the numbers of the rows. */
const numbersWide = (most: number) => 26 + String(most).length * 8;
const ONE_LINE = /[\r\n]+/g;
const Value = ({ text }: { text: string }) => <>{spelled(text.length > 300 ? `${text.slice(0, 300)}…` : text).toString().replace(ONE_LINE, " ↵ ")}</>;

/** The rows of `count` that are in view, and the space of those above and below. */
function useInView(box: RefObject<HTMLDivElement | null>, count: number): { from: number; to: number } {
  const [view, set] = useState({ top: 0, high: 900 });
  useLayoutEffect(() => {
    const it = box.current!;
    const see = () => set((was) => {
      const top = Math.floor(it.scrollTop / HIGH);
      return was.top === top && was.high === it.clientHeight ? was : { top, high: it.clientHeight };
    });
    see();
    const eye = new ResizeObserver(see);
    eye.observe(it);
    it.addEventListener("scroll", see, { passive: true });
    return () => {
      eye.disconnect();
      it.removeEventListener("scroll", see);
    };
  }, []);
  const from = Math.max(0, Math.min(view.top, count) - MORE);
  return { from, to: Math.min(count, view.top + Math.ceil(view.high / HIGH) + MORE) };
}
const Space = ({ rows, span }: { rows: number; span: number }) => (rows > 0 ? <tr aria-hidden style={{ height: rows * HIGH }}><td colSpan={span} /></tr> : null);

type Attach = { at: Conversation; path: string };
function Grid({ head, rows, all, numbers, sort, sortBy, spot, attach, lacks }: {
  head: string[]; rows: Row[]; all: Row[]; numbers: boolean[]; sort: { at: number; isDown: boolean } | null; sortBy: (at: number) => void; spot: Spot; attach: Attach | null; lacks: string;
}) {
  const box = useSpot(spot);
  const [picked, pick] = useState<[a: number, b: number] | null>(null);
  const [left, setLeft] = useState(0);
  const { from, to } = useInView(box, rows.length);
  const widths = useMemo(() => widthsOf(head, all), [head, all]);
  const numbered = numbersWide(all.at(-1)?.n ?? 1);
  // What is picked are places in the list, which are others now.
  useEffect(() => pick(null), [rows]);
  const [first, last] = picked ? [Math.min(...picked), Math.max(...picked)] : [-1, -1];
  const chosen = picked ? rows.slice(first, last + 1) : [];
  return (
    <div ref={box} className="vwb scroll" onScroll={({ currentTarget }) => picked && setLeft(currentTarget.scrollLeft)}>
      <table aria-rowcount={rows.length + 1} style={{ width: widths.reduce((sum, it) => sum + it, numbered) }}>
        <colgroup><col style={{ width: numbered }} />{widths.map((it, n) => <col key={n} style={{ width: it }} />)}</colgroup>
        <thead><tr><th className="n" />{head.map((it, n) => (
          <th key={n} className={numbers[n] ? "num" : ""} aria-sort={sort?.at === n ? (sort.isDown ? "descending" : "ascending") : undefined}>
            <button type="button" title={`Sort by ${it}`} onClick={() => sortBy(n)}><span className="cut">{spelled(it)}</span>{sort?.at === n && <Ui of={sort.isDown ? "chevron-down" : "chevron-up"} size={12} />}</button>
          </th>
        ))}</tr></thead>
        <tbody>
          <Space rows={from} span={head.length + 1} />
          {rows.slice(from, to).map((it, k) => {
            const n = from + k;
            return (
              <tr key={it.n} aria-rowindex={n + 2} className={n >= first && n <= last ? "s" : ""}>
                <td
                  className={`n ${attach ? "" : "still"}`} title={attach ? "Choose this row. With Shift, all up to it" : undefined}
                  onMouseDown={(event) => {
                    event.preventDefault();
                    if (!attach) return;
                    setLeft(box.current!.scrollLeft);
                    pick(event.shiftKey && picked ? [picked[0], n] : [n, n]);
                  }}
                  onMouseEnter={(event) => event.buttons & 1 && picked && pick([picked[0], n])}
                >{it.n}</td>
                {head.map((_, k) => {
                  const text = it.cells[k] ?? "";
                  return <td key={k} className={numbers[k] ? "num" : ""} title={text.length * 7.4 > widths[k]! - 24 ? text.slice(0, 1000) : undefined}><Value text={text} /></td>;
                })}
              </tr>
            );
          })}
          <Space rows={rows.length - to} span={head.length + 1} />
        </tbody>
      </table>
      {!rows.length && <p className="none" style={{ padding: 20 }}>{lacks}</p>}
      {picked && attach && chosen.length > 0 && (
        <Beside top={(first + 1) * HIGH} bottom={(last + 2) * HIGH} left={left}>
          <PickedBar
            at={attach.at} of={null} name={chosen.length === 1 ? `Row ${chosen[0]!.n}` : `${chosen.length.toLocaleString()} rows`} canAttach clear={() => pick(null)}
            attach={(note) => {
              const ns = chosen.map((it) => it.n);
              // With the names of the columns they are no stretch of the file.
              attach.at.attachLines({ excerpt: { path: attach.path, first: Math.min(...ns), last: Math.max(...ns), text: csvOf([head, ...chosen.map((it) => it.cells)]).replaceAll("\r\n", "\n"), part: true }, ...(note ? { note } : {}) });
            }}
          />
        </Beside>
      )}
    </div>
  );
}

const Filter = ({ typed, type }: { typed: string; type: (it: string) => void }) => (
  <label className="vwq well"><Icon of="FILTER" /><input data-filter type="text" aria-label="Filter the rows" placeholder="Filter rows" value={typed} onChange={(event) => type(event.target.value)} onKeyDown={(event) => event.key === "Escape" && typed && (event.stopPropagation(), type(""))} /></label>
);
const counted = (n: number, what: string) => `${n.toLocaleString()} ${what}${n === 1 ? "" : "s"}`;

/** Rows that can be sorted and filtered, with what is said of them under them. */
function Rows({ head, rows, facts, isCut = false, spot, attach, lacks = "This table has no rows.", above }: { head: string[]; rows: Row[]; facts: string[]; isCut?: boolean; spot: Spot; attach: Attach | null; lacks?: string; above?: ReactNode }) {
  const [typed, type] = useState("");
  const [sort, setSort] = useState<{ at: number; isDown: boolean } | null>(null);
  const numbers = useMemo(() => numbersIn(head, rows), [head, rows]);
  const shown = useMemo(() => seen(rows, typed, sort, !!sort && !!numbers[sort.at]), [rows, typed, sort, numbers]);
  const count = typed.trim() ? `${shown.length.toLocaleString()} of ${counted(rows.length, "row")}` : `${isCut ? "First " : ""}${counted(rows.length, "row")}`;
  return (
    <>
      <div className={`paper vw ${above ? "vwdb" : ""}`}>
        {above}
        <Grid
          {...{ head, numbers, sort, spot, attach }} rows={shown} all={rows} lacks={typed.trim() ? "No row has that." : lacks}
          sortBy={(at) => setSort(sort?.at !== at ? { at, isDown: false } : sort.isDown ? null : { at, isDown: true })}
        />
      </div>
      <Foot facts={[count, ...facts]}><Filter typed={typed} type={type} /></Foot>
    </>
  );
}

/** A file with values between commas. */
export function SheetView({ text, size, path, spot, at }: { text: string; size: number; path: string; spot: Spot; at: Attach["at"] | null }) {
  const it = useMemo(() => sheetOf(text, /\.tsv$/i.test(path)), [text, path]);
  return <Rows head={it.head} rows={it.rows} isCut={it.isCut} facts={[counted(it.head.length, "column"), sized(size)]} spot={spot} attach={at && { at, path }} />;
}

const QUIET: Spot = { top: 0, left: 0, height: 0 };
/** The tables of a database, which are only looked at. `hasLog` says that there is more in a file beside it. */
export function DatabaseView({ bytes, hasLog, fails }: { bytes: Bytes; hasLog: boolean; fails: (why: string) => void }) {
  const { it, problem } = useRead(bytes, async (isOver) => {
    const own = await Database.open(bytes);
    return { own, tables: await own.tables(isOver) };
  });
  const [name, choose] = useState<string | null>(null);
  useEffect(() => {
    if (problem) fails(`${problem.message}.`);
  }, [problem]);
  const table = it?.tables.find((one) => one.name === name) ?? it?.tables[0];
  const facts = ["SQLite, read only", sized(bytes.size), ...(hasLog ? ["Newest changes are not in it yet"] : [])];
  if (!it) return <><div className="paper vw"><ComingText isCode label="Reading the tables" /></div><Foot facts={facts} /></>;
  if (!table) return <><div className="paper vw"><p className="none" style={{ padding: 20 }}>This database has no tables.</p></div><Foot facts={facts} /></>;
  const tabs = (
    <div className="vwts" role="tablist" aria-label="Tables">
      {it.tables.map((one) => <button key={one.name} type="button" role="tab" className="tx" aria-selected={one === table} onClick={() => choose(one.name)}><Ui of="table" size={14} />{spelled(one.name)}</button>)}
    </div>
  );
  return <TableRows key={table.name} own={it.own} table={table} facts={facts} above={tabs} />;
}
function TableRows({ own, table, facts, above }: { own: Database; table: Kept; facts: string[]; above: ReactNode }) {
  const { it, problem } = useRead(own, async (isOver) => {
    const { rows, hasMore } = await own.rows(table, undefined, isOver);
    return { hasMore, head: table.columns.map((one) => one.name), rows: rows.map((cells, n): Row => ({ n: n + 1, cells: cells.map((one) => one ?? "") })) };
  });
  const spot = useRef({ ...QUIET });
  if (!it)
    return (
      <>
        <div className="paper vw vwdb">{above}<div className="vwb">{problem ? <p className="none" style={{ padding: 20 }}>{problem.message}.</p> : <ComingRows label="Reading the rows" as="row" rows={["70%", "62%", "74%", "66%", "70%", "58%"]} />}</div></div>
        <Foot facts={facts} />
      </>
    );
  return <Rows head={it.head} rows={it.rows} isCut={it.hasMore} facts={facts} spot={spot.current} attach={null} above={above} />;
}

/** What changed in a table, value by value. `instead` stands where that can't be told. */
export function SheetChange({ before, after, path, instead }: { before: string; after: string; path: string; instead: ReactNode }) {
  const it = useMemo(() => {
    const isTabs = /\.tsv$/i.test(path);
    const [was, is]: Sheet[] = [sheetOf(before, isTabs), sheetOf(after, isTabs)];
    const change = changesIn(was!, is!);
    return change && { ...change, numbers: numbersIn(is!.head, is!.rows), names: is!.head };
  }, [before, after, path]);
  const box = useRef<HTMLDivElement>(null);
  const { from, to } = useInView(box, it?.rows.length ?? 0);
  const widths = useMemo(() => {
    if (!it) return [];
    const flat = it.rows.slice(0, 400).flatMap((row) => (row.is === "gap" ? [] : [{ cells: row.cells.map((one) => (typeof one === "string" ? one : `${one[0]} ${one[1]}`)) }]));
    return widthsOf(it.head.map((one) => one.name), flat);
  }, [it]);
  if (!it) return <div ref={box} style={{ display: "contents" }}>{instead}</div>;
  const isNumber = it.head.map((one) => !!it.numbers[it.names.indexOf(one.name)]);
  const numbered = numbersWide(Math.max(1, ...it.rows.slice(-3).map((row) => (row.is === "gap" ? 0 : row.n))));
  const { counts, head } = it;
  const columns = (is: "new" | "gone") => head.filter((one) => one.is === is).length;
  const facts = [
    ...(counts.other ? [`${counted(counts.other, "row")} changed`] : []), ...(counts.new ? [`${counts.new.toLocaleString()} new`] : []), ...(counts.gone ? [`${counts.gone.toLocaleString()} removed`] : []),
    ...(columns("new") ? [`${counted(columns("new"), "column")} new`] : []), ...(columns("gone") ? [`${counted(columns("gone"), "column")} removed`] : []),
  ];
  return (
    <>
      <div className="paper vw"><div ref={box} className="vwb vwtc scroll"><table style={{ width: widths.reduce((sum, one) => sum + one, numbered) }}>
        <colgroup><col style={{ width: numbered }} />{widths.map((one, n) => <col key={n} style={{ width: one }} />)}</colgroup>
        <thead><tr><th className="n" />{head.map((one, n) => <th key={n} className={`${isNumber[n] ? "num" : ""} ${one.is === "same" ? "" : `h-${one.is}`}`}><span className="cut" title={one.is === "new" ? "A new column" : one.is === "gone" ? "This column is gone" : undefined}>{spelled(one.name)}</span></th>)}</tr></thead>
        <tbody>
          <Space rows={from} span={head.length + 1} />
          {it.rows.slice(from, to).map((row, k) => <ChangedRow key={from + k} row={row} head={head} isNumber={isNumber} />)}
          <Space rows={it.rows.length - to} span={head.length + 1} />
        </tbody>
      </table></div></div>
      <Foot facts={facts.length ? facts : ["Every value is the same"]} />
    </>
  );
}
function ChangedRow({ row, head, isNumber }: { row: Change; head: { is: string }[]; isNumber: boolean[] }) {
  if (row.is === "gap") return <tr className="gap"><td colSpan={head.length + 1}>{counted(row.count, "row")} {row.count === 1 ? "is" : "are"} the same</td></tr>;
  return (
    <tr className={`v-${row.is}`}>
      <td className="n still" title={{ same: undefined, other: "Some values changed", new: "A new row", gone: "This row is gone" }[row.is]}>{row.n}</td>
      {row.cells.map((one, n) => (
        <td key={n} className={`${isNumber[n] ? "num" : ""} ${typeof one === "string" ? "" : "c"}`} title={typeof one === "string" ? undefined : `Before ${one[0] || "nothing"}, now ${one[1] || "nothing"}`}>
          {typeof one === "string" ? <Value text={one} /> : <>{one[0] && <del><Value text={one[0]} /></del>}{one[0] && one[1] && " "}{one[1] && <ins><Value text={one[1]} /></ins>}</>}
        </td>
      ))}
    </tr>
  );
}
