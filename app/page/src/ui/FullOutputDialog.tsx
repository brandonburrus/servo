import { memo, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { FullOutput } from "../model/output";
import { useStore } from "../model/store";
import { ComingText } from "./Coming";
import { Dialog } from "./Dialog";
import { FindBar } from "./FindBar";
import { lightOff, lightUp, rangesIn } from "./found";
import { Icon } from "./icons";
import { useCopy } from "./Parts";
import { Told } from "./Told";
import { isCommand } from "../model/system";

const LINE = 20;
const Piece = memo(({ text, at }: { text: string; at: number }) => (
  <div data-piece={at} className="opiece" style={{ containIntrinsicSize: `auto ${(text.split("\n").length) * LINE}px` }}>{text}</div>
));
const sizeOf = (bytes: number) => (bytes < 1e6 ? `${Math.max(1, Math.round(bytes / 1e3))} kB` : `${(bytes / 1e6).toFixed(bytes < 1e7 ? 1 : 0)} MB`);

/** All that a command printed. It opens where the conversation leaves off, which is after `skipped` lines. */
export function FullOutputDialog({ title, facts, from, skipped, close }: {
  title: string; facts: string[]; from: FullOutput; skipped: number; close: () => void;
}) {
  useStore(from);
  const box = useRef<HTMLDivElement>(null);
  const [calls, setCalls] = useState(0);
  const [isDone, copy] = useCopy(() => from.whole);
  useEffect(() => {
    void from.go();
    return () => from.stop();
  }, [from]);

  // Where the part that was left out begins, until the owner scrolls.
  const isPlaced = useRef(false);
  useLayoutEffect(() => {
    if (isPlaced.current || !from.pieces.length || (from.lines < skipped && from.isReading)) return;
    isPlaced.current = true;
    if (skipped < 3) return;
    const found = findLine(box.current!, skipped);
    if (found) box.current!.scrollTop += found - box.current!.getBoundingClientRect().top - 3 * LINE;
  });

  const { now, pattern, count } = from;
  const spot = `${from.place} ${from.text}`;
  const seen = useRef("");
  useLayoutEffect(() => {
    const it = box.current!;
    const mark = () => {
      if (!from.pattern) return lightOff();
      const view = it.getBoundingClientRect();
      const all: Range[] = [];
      let main: Range | null = null;
      for (const piece of it.querySelectorAll<HTMLElement>("[data-piece]")) {
        const at = Number(piece.dataset.piece);
        const isNow = at === from.now?.piece;
        if (!from.countOf(at)) continue;
        const rect = piece.getBoundingClientRect();
        if (!isNow && (rect.bottom < view.top - 400 || rect.top > view.bottom + 400)) continue;
        const ranges = rangesIn(piece, from.pattern);
        all.push(...ranges);
        if (isNow) main = ranges[from.now!.nth] ?? null;
      }
      lightUp(all, main);
      return main;
    };
    if (seen.current !== spot && from.now) {
      seen.current = spot;
      const piece = it.querySelector(`[data-piece="${from.now.piece}"]`)!;
      const { top, height } = it.getBoundingClientRect();
      // It is only laid out once it is near.
      const near = piece.getBoundingClientRect();
      if (near.bottom < top || near.top > top + height) it.scrollTop += near.top - top;
      const range = rangesIn(piece, from.pattern!)[from.now.nth];
      const rect = range?.getBoundingClientRect();
      if (rect && (rect.top < top + 30 || rect.bottom > top + height - 30)) it.scrollTop += rect.top - top - height * 0.4;
    }
    mark();
    let frame = 0;
    const later = () => {
      frame ||= requestAnimationFrame(() => {
        frame = 0;
        mark();
      });
    };
    it.addEventListener("scroll", later, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      it.removeEventListener("scroll", later);
      lightOff();
    };
  }, [spot, pattern, count, from.pieces.length, now?.piece]);

  const inView = () => {
    const { top } = box.current!.getBoundingClientRect();
    const all = [...box.current!.querySelectorAll<HTMLElement>("[data-piece]")];
    return Math.max(0, all.findIndex((it) => it.getBoundingClientRect().bottom > top));
  };
  const all = from.next === null ? `${from.lines.toLocaleString("en-US")} ${from.lines === 1 ? "line" : "lines"}` : null;
  return (
    <Dialog
      title={[title, [...facts, ...(all ? [all] : [])].join(", ")].filter(Boolean).join(" · ")} className="whole" width={1080} close={close}
      tools={
        <>
          <div className="well findw">
            <FindBar
              text={from.text} count={from.count} place={from.place} isReading={from.isReading} calls={calls} name="Find in the output" enter="below" stays
              look={(text) => from.look(text, inView())} go={(to) => from.step(to === "below" ? 1 : -1)}
              close={() => (from.text ? from.look("", 0) : close())}
            />
          </div>
          <button type="button" className="ib" aria-label="Copy the whole output" title="Copy the whole output" disabled={from.next !== null} onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>
        </>
      }
    >
      <div
        className="paper scroll oall" ref={box} data-first tabIndex={0} role="group" aria-label="The whole output"
        onKeyDown={(event) => {
          if (event.key !== "f" || !isCommand(event)) return;
          event.preventDefault();
          setCalls((n) => n + 1);
        }}
      >
        {from.pieces.map((text, at) => <Piece key={at} text={text} at={at} />)}
        {!from.pieces.length && !from.problem && (from.next === null ? <span style={{ color: "var(--dim)" }}>It printed nothing</span> : <ComingText isCode label="Reading the output" className="skn" />)}
      </div>
      {from.problem ? <Told isError text={from.problem.message} hint={from.problem.hint} />
      : from.next !== null && !from.isReading && from.bytes !== null && (
        <footer>
          <span className="cut2">These are the first {sizeOf(from.next)} of {sizeOf(from.bytes)}</span>
          <button type="button" className="ch lt" onClick={() => void from.go()}>Read more</button>
        </footer>
      )}
    </Dialog>
  );
}

/** Where line `n` begins on the screen, when it is there. */
function findLine(box: HTMLElement, n: number): number | null {
  let left = n;
  for (const piece of box.querySelectorAll("[data-piece]")) {
    const node = piece.firstChild as Text;
    const lines = node.data.split("\n");
    if (left >= lines.length) {
      left -= lines.length;
      continue;
    }
    // It is only laid out once it is near.
    box.scrollTop += piece.getBoundingClientRect().top - box.getBoundingClientRect().top;
    const range = document.createRange();
    const at = lines.slice(0, left).reduce((all, it) => all + it.length + 1, 0);
    range.setStart(node, Math.min(at, node.length));
    range.setEnd(node, Math.min(at + 1, node.length));
    return range.getBoundingClientRect().top;
  }
  return null;
}
