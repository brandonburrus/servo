import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Diff, type Fold, type Line, type Picked, type Row, blockAt, isPicked, reach } from "../model/diff";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { Ui } from "./icons";
import { Beside } from "./PickedBar";

/** The height of a row, as `.ln` has it. All are the same, so that only those near the view are drawn. */
const HEIGHT = 21;
const EDGE = 10;
/** Rows are drawn in steps of this many, and one step beyond each end of the view. */
const STEP = 40;
/** The number and the sign before a line, and the space after it. */
const BESIDE = 78;

type Side = "before" | "after";
const SIDES: Side[] = ["before", "after"];

const WAYS = { up: "chevron-up", down: "chevron-down", both: "chevrons-up-down" } as const;

const lineOf = (row: Row, column: Side | null): Line | null =>
  row.kind === "line" ? row.line : row.kind === "pair" ? row[column!] : null;

/** One row of a column. */
const LineView = memo(function LineView({ row, diff, column, isOn, isNew }: {
  row: Row; diff: Diff; column: Side | null; isOn: boolean; isNew: boolean;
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
      <span style={{ whiteSpace: "pre", tabSize: 4 }}>
        {diff.colorsOf(line).map((it, at) => <span key={at} style={it.color ? { color: `var(${it.color})` } : {}}>{it.text}</span>)}
      </span>
    </div>
  );
});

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

/**
 * How a file differs, in one column or with both sides beside each other. With `pick`, the owner can pick lines, and
 * `children` stand beside the picked ones.
 */
export function Lines({ diff, columns, picked = null, pick, most, label, marked, children }: {
  /** The numbers of lines that are others than before, in a file that is shown as it is. */
  marked?: ReadonlySet<number> | undefined;
  diff: Diff; columns: 1 | 2; picked?: Picked | null; pick?: (it: Picked | null) => void;
  /** How high it gets, when it does not fill what it is in. */
  most?: number; label: string; children?: React.ReactNode;
}) {
  const box = useRef<HTMLDivElement>(null);
  const [near, setNear] = useState({ from: 0, to: 2 * STEP });
  const rows = useStore(diff).rows(columns);
  const see = () => {
    const it = box.current!;
    const first = Math.floor(it.scrollTop / HEIGHT / STEP) - 1;
    const last = Math.ceil((it.scrollTop + it.clientHeight) / HEIGHT / STEP) + 1;
    const next = { from: Math.max(0, first * STEP), to: last * STEP };
    setNear((was) => (was.from === next.from && was.to === next.to ? was : next));
  };
  useLayoutEffect(() => {
    const eye = new ResizeObserver(see);
    eye.observe(box.current!);
    return () => eye.disconnect();
  }, []);

  // Picking with the mouse, from the first line to where the button is let go.
  const drag = useRef<{ from: number; side: Side | null } | null>(null);
  // What stands beside them would be in the way of the pointer.
  const [isDragging, setDragging] = useState(false);
  useEffect(() => {
    const end = () => {
      drag.current = null;
      setDragging(false);
    };
    window.addEventListener("mouseup", end);
    return () => window.removeEventListener("mouseup", end);
  }, []);
  const spotOf = (event: React.MouseEvent) => {
    const at = (event.target as Element).closest<HTMLElement>("[data-at]")?.dataset.at;
    const side = (event.target as Element).closest<HTMLElement>("[data-side]")?.dataset.side as Side | undefined;
    return at === undefined ? null : { at: Number(at), side: side ?? null };
  };
  const down = (event: React.MouseEvent) => {
    const spot = event.button === 0 && spotOf(event);
    if (!spot || !pick) return;
    const { at, side } = spot;
    if (event.detail > 1) return pick(blockAt(diff, at, side));
    if (event.shiftKey && picked && picked.side === side) {
      drag.current = { from: picked.a, side };
      setDragging(true);
      return pick(reach(diff, picked.a, at, side));
    }
    // A click on the only line that is picked lets go of it.
    if (picked && picked.a === at && picked.b === at && picked.side === side) return pick(null);
    drag.current = { from: at, side };
    setDragging(true);
    pick({ a: at, b: at, side });
  };
  const over = (event: React.MouseEvent) => {
    const from = drag.current;
    const spot = from && spotOf(event);
    if (!spot || spot.side !== from.side) return;
    const next = reach(diff, from.from, spot.at, from.side);
    if (next.a !== picked?.a || next.b !== picked.b) pick?.(next);
  };
  /** The number of a line is a button for those who don't use a mouse. */
  const press = (event: React.MouseEvent) => {
    const spot = event.detail === 0 && spotOf(event);
    if (spot) pick?.({ a: spot.at, b: spot.at, side: spot.side });
  };

  useEffect(() => {
    if (!picked) return;
    const copy = (event: ClipboardEvent) => {
      const { activeElement } = document;
      if (!getSelection()?.isCollapsed || activeElement?.matches("input,textarea,[contenteditable]")) return;
      event.clipboardData?.setData("text/plain", diff.lines.filter((it) => isPicked(it, picked, picked.side)).map((it) => it.text).join("\n"));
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
      ref={box} className="paper scroll" role="group" aria-label={label} onScroll={see}
      style={{ ...(most ? { maxHeight: most } : { flex: 1, minHeight: 0 }), borderRadius: most ? 12 : "var(--inner)", overflowX: "hidden", overflowY: "auto" }}
      {...(pick ? { onMouseDown: down, onMouseOver: over, onClick: press } : {})}
    >
      <div style={{ position: "relative", display: "flex", minHeight: "100%", boxSizing: "border-box", height: rows.length * HEIGHT + 2 * EDGE + (children ? 44 : 0) }}>
        {(columns === 1 ? [null] : SIDES).map((side, n) => (
          <div
            key={side ?? ""} ref={(it) => void (halves.current[n] = it)} className={`scroll half ${side ?? ""}`}
            {...(side ? { "data-side": side, onScroll: follow } : {})}
          >
            <div className="ln" style={{ display: "block", padding: `${EDGE + near.from * HEIGHT}px 0 0`, minWidth: `max(100%, calc(${diff.longest}ch + ${BESIDE}px))`, width: "min-content" }}>
              {own.map((row, at) => {
                const line = lineOf(row, side);
                return <LineView key={near.from + at} row={row} diff={diff} column={side} isOn={!!line && isPicked(line, picked, side)} isNew={!!line && !!marked?.has(line.n)} />;
              })}
            </div>
          </div>
        ))}
        {children && last >= 0 && (
          <Beside isHidden={isDragging} left={picked?.side === "after" ? "50%" : 0} top={EDGE + (first < 0 ? last : first) * HEIGHT} bottom={EDGE + (last + 1) * HEIGHT}>{children}</Beside>
        )}
      </div>
    </div>
  );
}
