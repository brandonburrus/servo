import { Fragment, memo, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { type Diff, type Fold, type Line, type Picked, type Row, blockAt, cutOf, excerptOf, isPicked, reach, wordAt } from "../model/diff";
import type { Colored } from "../model/colors";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { FindInFile } from "../model/find-in-file";
import { ROOM, bringAcross, useSought } from "./FindInFile";
import { lightUp } from "./found";
import { Ui } from "./icons";
import { Beside } from "./PickedBar";

/** The height of a row, as `.ln` has it. All are the same, so that only those near the view are drawn. */
const HEIGHT = 21;
/** What is free above and below the rows. In the side panel the first one stands right under the name of the file. */
const EDGE = 10;
/** For what can't be searched. */
const NOWHERE = new FindInFile();
/** Rows are drawn in steps of this many, and one step beyond each end of the view. */
const STEP = 40;
/** The number and the sign before a line, and the space after it. */
const BESIDE = 78;

type Side = "before" | "after";
const SIDES: Side[] = ["before", "after"];

const WAYS = { up: "chevron-up", down: "chevron-down", both: "chevrons-up-down" } as const;

const lineOf = (row: Row, column: Side | null): Line | null =>
  row.kind === "line" ? row.line : row.kind === "pair" ? row[column!] : null;

/** How many characters of the line in `words` are before `x`. The page has no text selection of its own there, and none is drawn while it scrolls. */
function columnAt(words: Element, x: number): number {
  const texts = document.createTreeWalker(words, NodeFilter.SHOW_TEXT);
  const range = document.createRange();
  let before = 0;
  for (let node = texts.nextNode() as Text | null; node; node = texts.nextNode() as Text | null) {
    range.selectNodeContents(node);
    if (range.getBoundingClientRect().right > x) {
      let [low, high] = [0, node.length];
      while (low < high) {
        const at = (low + high) >> 1;
        range.setStart(node, at);
        range.setEnd(node, at + 1);
        const { left, right } = range.getBoundingClientRect();
        if ((left + right) / 2 < x) low = at + 1;
        else high = at;
      }
      // Never into the middle of a character that takes two.
      return before + (/[\uDC00-\uDFFF]/.test(node.data[low] ?? "") ? low + 1 : low);
    }
    before += node.length;
  }
  return before;
}

/** One row of a column. The characters from `from` to `to` are selected. */
const LineView = memo(function LineView({ row, diff, column, isOn, isNew, from, to }: {
  row: Row; diff: Diff; column: Side | null; isOn: boolean; isNew: boolean; from: number | undefined; to: number | undefined;
}) {
  if (row.kind === "gap") {
    if (row.fold) return <Folded fold={row.fold} diff={diff} column={column} />;
    return <div className="ln gap"><span className="n">{column === "after" ? "" : "⋯"}</span><span className="k" /><span className="cut">{column === "after" ? "" : spelled(row.name)}</span></div>;
  }
  const line = lineOf(row, column);
  if (!line) return <div className="ln lack" />;
  const n = column === "before" ? line.old : line.n;
  const kind = line.side === "after" ? "a" : line.side === "before" ? "d" : "";
  return (
    <div className={`ln ${kind} ${isNew ? "m" : ""} ${isOn ? "s" : ""}`} data-at={line.at}>
      <button type="button" className="n" aria-label={`Select line ${n}`} aria-pressed={isOn}>{n}</button>
      <span className="k">{kind === "a" ? "+" : kind === "d" ? "−" : ""}</span>
      <span data-words style={{ whiteSpace: "pre", tabSize: 4 }}>
        {selected(diff.colorsOf(line), from, to).map((it, at) => <span key={at} className={it.isOn ? "sl" : undefined} style={it.color ? { color: `var(${it.color})` } : {}}>{it.text}</span>)}
        {to === Infinity && <span className="sl"> </span>}
      </span>
    </div>
  );
});

/** One place that a search found: a row, the side where it has two, and the characters there. */
interface Hit { row: number; side: Side | null; from: number; to: number }

/** The characters of `words` from `from` to `to`. */
function partOf(words: Element, from: number, to: number): Range | null {
  const range = document.createRange();
  const texts = document.createTreeWalker(words, NodeFilter.SHOW_TEXT);
  let [at, hasBegun] = [0, false];
  for (let node = texts.nextNode() as Text | null; node; node = texts.nextNode() as Text | null) {
    const end = at + node.length;
    if (!hasBegun && from < end) {
      range.setStart(node, from - at);
      hasBegun = true;
    }
    if (hasBegun && to <= end) {
      range.setEnd(node, to - at);
      return range;
    }
    at = end;
  }
  return null;
}

/** `parts` cut where the selection begins and ends. */
function selected(parts: Colored[], from: number | undefined, to = 0): (Colored & { isOn?: boolean })[] {
  if (from === undefined) return parts;
  let at = 0;
  return parts.flatMap((it) => {
    const [a, b] = [from, to].map((edge) => Math.min(Math.max(edge - at, 0), it.text.length)) as [number, number];
    at += it.text.length;
    return [
      { ...it, text: it.text.slice(0, a) }, { ...it, text: it.text.slice(a, b), isOn: true }, { ...it, text: it.text.slice(b) },
    ].filter((one) => one.text);
  });
}

/** A row that stands for unchanged lines, and shows them. In two columns the second one only continues it. */
function Folded({ fold, diff, column }: { fold: Fold; diff: Diff; column: Side | null }) {
  const count = fold.to - fold.from + 1;
  const isSecond = column === "after";
  return (
    <button type="button" className="ln gap more" tabIndex={isSecond ? -1 : 0} aria-hidden={isSecond || undefined} onClick={() => diff.unfold(fold)}>
      {!isSecond && (
        <span className="unfl">
          <span className="n"><Ui of={WAYS[diff.wayOf(fold)]} size={13} /></span><span className="k" />
          <span>{count.toLocaleString()} unchanged {count === 1 ? "line" : "lines"}</span>
          {fold.name && <span className="cut fn">{spelled(fold.name)}</span>}
        </span>
      )}
    </button>
  );
}

/** What stands under lines of the code, and how far down each row is with it. */
class Spaces {
  constructor(private readonly noted: { row: number; at: number }[], private readonly heights: ReadonlyMap<number, number>) {}
  of = (at: number) => this.heights.get(at) ?? 0;
  /** Where `row` begins. */
  topOf(row: number): number {
    return this.noted.reduce((top, it) => (it.row < row ? top + this.of(it.at) : top), row * HEIGHT);
  }
  /** The row at `y`. What stands under one belongs to it. */
  rowAt(y: number): number {
    let more = 0;
    for (const it of this.noted) {
      const end = (it.row + 1) * HEIGHT + more;
      if (y < end) break;
      more += this.of(it.at);
      if (y < end + this.of(it.at)) return it.row;
    }
    return Math.floor((y - more) / HEIGHT);
  }
}

/** Something under a line, which says how high it is before it is painted. */
function Under({ at, tell, children }: { at: number; tell: (at: number, height: number) => void; children: React.ReactNode }) {
  const own = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const see = () => own.current && tell(at, own.current.offsetHeight);
    const eye = new ResizeObserver(see);
    eye.observe(own.current!);
    see();
    return () => eye.disconnect();
  }, [at]);
  return <div ref={own} className="under" style={{ display: "flow-root" }}>{children}</div>;
}
const NO_NOTES: ReadonlyMap<number, React.ReactNode> = new Map();

/**
 * How a file differs, in one column or with both sides beside each other. With `pick`, the owner can select lines or text, and
 * `children` stand beside the picked ones.
 */
export function Lines({ diff, columns, picked = null, pick, most, label, marked, find = NOWHERE, notes = NO_NOTES, children }: {
  /** What stands under lines, such as what a reviewer wrote, by the `at` of each line. */
  notes?: ReadonlyMap<number, React.ReactNode>;
  /** The search in it, where there is one. */
  find?: FindInFile;
  /** The numbers of lines that are others than before, in a file that is shown as it is. */
  marked?: ReadonlySet<number> | undefined;
  diff: Diff; columns: 1 | 2; picked?: Picked | null; pick?: (it: Picked | null) => void;
  /** How high it gets, when it does not fill what it is in. */
  most?: number; label: string; children?: React.ReactNode;
}) {
  const above = most ? EDGE : 0;
  const box = useRef<HTMLDivElement>(null);
  const { isOpen: isSought } = useStore(find);
  const room = isSought ? ROOM : 0;
  const [near, setNear] = useState({ from: 0, to: 2 * STEP });
  const rows = useStore(diff).rows(columns);
  const [heights, setHeights] = useState<ReadonlyMap<number, number>>(new Map());
  const tell = (at: number, height: number) => setHeights((was) => (was.get(at) === height ? was : new Map(was).set(at, height)));
  const spaces = useMemo(() => new Spaces(notes.size ? rows.flatMap((row, n) => {
    const at = (row.kind === "line" ? [row.line] : row.kind === "pair" ? [row.after, row.before] : []).find((it) => it && notes.has(it.at))?.at;
    return at === undefined ? [] : [{ row: n, at }];
  }) : [], heights), [rows, notes, heights]);
  const see = () => {
    const it = box.current!;
    const first = Math.floor(seen.current.rowAt(it.scrollTop) / STEP) - 1;
    const last = Math.ceil((seen.current.rowAt(it.scrollTop + it.clientHeight) + 1) / STEP) + 1;
    const next = { from: Math.max(0, first * STEP), to: last * STEP };
    setNear((was) => (was.from === next.from && was.to === next.to ? was : next));
  };
  const seen = useRef(spaces);
  seen.current = spaces;
  useLayoutEffect(() => {
    const eye = new ResizeObserver(see);
    eye.observe(box.current!);
    return () => eye.disconnect();
  }, []);

  const drawnAt = (hit: Hit, side: Side | null): Range | null => {
    const line = hit.side ?? side;
    const row = rows[hit.row];
    const at = row && lineOf(row, line)?.at;
    const words = at === undefined ? null : box.current!.querySelector(`${line ? `[data-side=${line}] ` : ""}[data-at="${at}"] [data-words]`);
    return words && partOf(words, hit.from, hit.to);
  };
  const now = useRef(0);
  const light = () => {
    const [all, main]: [Range[], Range[]] = [[], []];
    for (const [n, hit] of hits.current.entries()) {
      if (hit.row < near.from || hit.row >= near.to) continue;
      for (const side of columns === 1 || hit.side ? [null] : SIDES) {
        const range = drawnAt(hit, side);
        if (range) (n === now.current ? main : all).push(range);
      }
    }
    lightUp([...all, ...main], main[0] ?? null, "file-");
  };
  const hits = useSought<Hit>(find, box, rows, {
    all: (pattern) => rows.flatMap((row, at) => {
      const sides = row.kind === "pair" ? SIDES : [null];
      return sides.flatMap((side) => {
        const line = lineOf(row, side);
        return line ? [...diff.textOf(line).matchAll(pattern)].map((it): Hit => ({ row: at, side, from: it.index, to: it.index + it[0].length })) : [];
      });
    }),
    at: (it) => it.row,
    top: () => spaces.rowAt(box.current!.scrollTop - ROOM - above),
    mark: (_, at) => void (now.current = at),
    show: (hit) => {
      const it = box.current!;
      const y = ROOM + above + spaces.topOf(hit.row);
      if (y < it.scrollTop + ROOM + 8 || y + HEIGHT > it.scrollTop + it.clientHeight - 24) it.scrollTop = y - it.clientHeight / 3;
      see();
      requestAnimationFrame(() => {
        const range = box.current && drawnAt(hit, columns === 1 ? null : "after");
        const half = range?.startContainer.parentElement?.closest<HTMLElement>(".half");
        if (half) bringAcross(range!.getBoundingClientRect(), half, BESIDE);
      });
    },
  });
  // The rows near the view are others after each step of scrolling.
  useLayoutEffect(() => {
    if (isSought) light();
    else if (wasLit.current) lightUp([], null, "file-");
    wasLit.current = isSought;
  });
  const wasLit = useRef(false);
  useEffect(() => () => {
    if (wasLit.current) lightUp([], null, "file-");
  }, []);

  /** The spot under the pointer: a line of `side`, the nearest one towards `from` where there is none, and how far into it. */
  const spotAt = (x: number, y: number, side: Side | null, from: number | null): { at: number; col: number } | null => {
    const it = box.current!;
    const view = it.getBoundingClientRect();
    const inside = Math.min(Math.max(y, view.top + 1), view.bottom - 1);
    const index = spaces.rowAt(inside - view.top + it.scrollTop - above - room);
    let at = Math.min(Math.max(index, 0), rows.length - 1);
    const row = rows[at];
    let line = row ? lineOf(row, side) : null;
    const start = from === null ? -1 : rows.findIndex((row) => lineOf(row, side)?.at === from);
    if (!line && start < 0) return null;
    const way = start > at ? 1 : -1;
    while (!line) {
      const next = rows[(at += way)];
      if (!next) return null;
      line = lineOf(next, side);
    }
    const length = diff.textOf(line).length;
    // Beside the rows it is the start of the first line, or the end of the last one.
    if (at !== index) return { at: line.at, col: index < at ? 0 : length };
    const words = it.querySelector(`${side ? `[data-side=${side}] ` : ""}[data-at="${line.at}"] [data-words]`);
    return { at: line.at, col: words ? Math.min(columnAt(words, x), length) : 0 };
  };

  // Picking with the mouse, from where the button goes down to where it is let go: whole lines by their numbers, and otherwise text.
  const drag = useRef<{ at: number; col: number | null; side: Side | null; x: number; y: number } | null>(null);
  // What stands beside them would be in the way of the pointer.
  const [isDragging, setDragging] = useState(false);
  const draw = () => {
    const from = drag.current;
    const spot = from && spotAt(from.x, from.y, from.side, from.at);
    if (!spot) return;
    const next = reach(diff, from.at, spot.at, from.side);
    if (from.col !== null) {
      next.from = from.col;
      next.to = next.b === spot.at ? spot.col : next.b > from.at ? Infinity : 0;
      if (next.a === next.b && next.from === next.to) return picked && pick?.(null);
    }
    if (next.a !== picked?.a || next.b !== picked.b || next.from !== picked.from || next.to !== picked.to) pick?.(next);
  };
  const drawn = useRef(draw);
  drawn.current = draw;
  useEffect(() => {
    if (!isDragging) return;
    const move = (event: MouseEvent) => {
      if (!drag.current) return;
      Object.assign(drag.current, { x: event.clientX, y: event.clientY });
      drawn.current();
    };
    const end = () => {
      drag.current = null;
      setDragging(false);
    };
    // Past an edge the lines go on, faster the farther the pointer is.
    let frame = requestAnimationFrame(function step() {
      const it = box.current;
      const at = drag.current;
      if (it && at) {
        const view = it.getBoundingClientRect();
        const past = (from: number, to: number, spot: number) => (spot < from ? spot - from : spot > to ? spot - to : 0) / 4;
        const [down, across] = [past(view.top, view.bottom, at.y), past(view.left, view.right, at.x)];
        if (down) it.scrollTop += down;
        const half = halves.current[at.side === "after" ? 1 : 0];
        if (across && half && at.col !== null) half.scrollLeft += across;
        if (down || across) drawn.current();
      }
      frame = requestAnimationFrame(step);
    });
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", end);
    return () => {
      cancelAnimationFrame(frame);
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", end);
    };
  }, [isDragging]);
  const down = (event: React.MouseEvent) => {
    const target = event.target as Element;
    if (event.button !== 0 || !pick || target.closest(".gap,.under")) return;
    const side = (target.closest<HTMLElement>("[data-side]")?.dataset.side as Side | undefined) ?? null;
    const spot = spotAt(event.clientX, event.clientY, side, null);
    if (!spot) return;
    const { at } = spot;
    const isNumber = !!target.closest(".n");
    // Something that is selected elsewhere would be what is copied.
    getSelection()?.removeAllRanges();
    const begin = (from: number, col: number | null) => {
      drag.current = { at: from, col, side, x: event.clientX, y: event.clientY };
      setDragging(true);
    };
    if (event.shiftKey && picked && picked.side === side) {
      const isText = picked.from !== undefined;
      begin(picked.a, isText ? picked.from! : isNumber ? null : at < picked.a ? Infinity : 0);
      return drawn.current();
    }
    if (isNumber) {
      if (event.detail > 1) return pick(blockAt(diff, at, side));
      // A click on the only line that is picked lets go of it.
      if (picked && picked.from === undefined && picked.a === at && picked.b === at && picked.side === side) return pick(null);
      begin(at, null);
      return pick({ a: at, b: at, side });
    }
    if (event.detail > 2) return pick({ a: at, b: at, side });
    if (event.detail === 2) {
      const [from, to] = wordAt(diff.textOf(diff.lines[at]!), spot.col);
      return from < to && pick({ a: at, b: at, side, from, to });
    }
    begin(at, spot.col);
    if (picked) pick(null);
  };
  /** The number of a line is a button for those who don't use a mouse. */
  const press = (event: React.MouseEvent) => {
    const target = event.target as Element;
    const at = event.detail === 0 && target.closest(".n") ? target.closest<HTMLElement>("[data-at]")?.dataset.at : undefined;
    const side = (target.closest<HTMLElement>("[data-side]")?.dataset.side as Side | undefined) ?? null;
    if (at !== undefined) pick?.({ a: Number(at), b: Number(at), side });
  };

  useEffect(() => {
    if (!picked) return;
    const copy = (event: ClipboardEvent) => {
      const { activeElement } = document;
      if (!getSelection()?.isCollapsed || activeElement?.matches("input,textarea,[contenteditable]")) return;
      const text = picked.from === undefined ? diff.lines.filter((it) => isPicked(it, picked, picked.side)).map((it) => it.text).join("\n")
        : excerptOf(diff, picked, "")?.excerpt.text;
      if (!text) return;
      event.clipboardData?.setData("text/plain", text);
      event.preventDefault();
    };
    document.addEventListener("copy", copy);
    return () => document.removeEventListener("copy", copy);
  }, [diff, picked]);

  const halves = useRef<(HTMLDivElement | null)[]>([]);
  const follow = (event: React.UIEvent<HTMLDivElement>) => {
    for (const it of halves.current) if (it && it !== event.currentTarget) it.scrollLeft = event.currentTarget.scrollLeft;
  };
  const rowOf = (at: number) => rows.findIndex((it) =>
    it.kind === "line" ? it.line.at === at : it.kind === "pair" && (it.before?.at === at || it.after?.at === at));
  const first = picked && children ? rowOf(Math.min(picked.a, picked.b)) : -1;
  const last = picked && children ? rowOf(Math.max(picked.a, picked.b)) : -1;
  const own = rows.slice(near.from, near.to);
  return (
    <div
      ref={box} className={`paper scroll ${isSought ? "fnr" : ""}`} {...(find === NOWHERE ? {} : { "data-sought": "" })} role="group" aria-label={label} onScroll={see}
      style={{ ...(most ? { maxHeight: most, borderRadius: 12 } : { flex: 1, minHeight: 0 }), overflowX: "hidden", overflowY: "auto" }}
      {...(pick ? { onMouseDown: down, onClick: press } : {})}
    >
      <div style={{ position: "relative", display: "flex", minHeight: "100%", boxSizing: "border-box", height: spaces.topOf(rows.length) + above + EDGE + (children ? 44 : 0) }}>
        {(columns === 1 ? [null] : SIDES).map((side, n) => (
          <div
            key={side ?? ""} ref={(it) => void (halves.current[n] = it)} className={`scroll half ${side ?? ""}`}
            {...(side ? { "data-side": side, onScroll: follow } : {})}
          >
            <div className="ln" style={{ display: "block", padding: `${above + spaces.topOf(near.from)}px 0 0`, minWidth: `max(100%, calc(${diff.longest}ch + ${BESIDE}px))`, width: "min-content" }}>
              {own.map((row, at) => {
                const line = lineOf(row, side);
                const cut = line && cutOf(line, picked, side);
                const view = <LineView key={near.from + at} row={row} diff={diff} column={side} from={cut?.[0]} to={cut?.[1]} isOn={!!line && !cut && isPicked(line, picked, side)} isNew={!!line && !!marked?.has(line.n)} />;
                if (!notes.size) return view;
                const noted = (row.kind === "line" ? [row.line] : row.kind === "pair" ? [row.after, row.before] : []).find((it) => it && notes.has(it.at));
                if (!noted) return view;
                // In two columns it is on the side of its line, and the other one leaves as much room.
                const isHere = side === null || (noted.side === "before") === (side === "before");
                return (
                  <Fragment key={near.from + at}>
                    {view}
                    {isHere ? <Under at={noted.at} tell={tell}>{notes.get(noted.at)}</Under> : <div className="under" style={{ height: spaces.of(noted.at) }} />}
                  </Fragment>
                );
              })}
            </div>
          </div>
        ))}
        {children && last >= 0 && (
          <Beside isHidden={isDragging} left={picked?.side === "after" ? "50%" : 0} top={above + spaces.topOf(first < 0 ? last : first)} bottom={above + spaces.topOf(last) + HEIGHT}>{children}</Beside>
        )}
      </div>
    </div>
  );
}
