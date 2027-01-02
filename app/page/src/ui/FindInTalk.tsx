import { useEffect, useLayoutEffect, useRef } from "react";
import type { Conversation } from "../model/conversation";
import type { Row } from "../model/rows";
import { useStore } from "../model/store";
import { FindBar } from "./FindBar";
import { lightOff, lightUp, rangesIn, reveal } from "./found";
import type { Reader } from "./reader";

/** The newest block that reaches into the view. */
export function lastInView(): number {
  const all = document.querySelectorAll<HTMLElement>(".read [data-b]");
  const end = innerHeight - 120;
  for (let at = all.length - 1; at >= 0; at -= 1) {
    const { top, height } = all[at]!.getBoundingClientRect();
    if (height && top < end) return Number(all[at]!.dataset.b);
  }
  return Infinity;
}

/** The search in a conversation: its field, what it lights up, and the way to what it found. */
export function FindInTalk({ at, box, read, rows }: {
  at: Conversation; box: React.RefObject<HTMLDivElement | null>; read: React.RefObject<Reader | null>; rows: Row[];
}) {
  const find = useStore(at.find);
  const { now, pattern, isOpen, count } = find;
  const spot = now ? `${now.order} ${now.nth} ${find.text}` : "";
  /** What was brought into view last, so that what comes meanwhile does not take the owner back there. */
  const seen = useRef("");

  // Older blocks come when something in them is shown, and folded work opens around it.
  useEffect(() => {
    if (!now) return at.transcript.peek(null);
    const { order } = now;
    let isOver = false;
    void at.loadBack(order).then(() => {
      if (!isOver) at.transcript.peek(order);
    });
    return () => {
      isOver = true;
    };
  }, [now?.order]);

  /** The diagram whose text is shown, or the long code that is open, because the search is in it. */
  const sought = useRef<Element | null>(null);
  const seek = (it: Element | null) => {
    if (sought.current === it) return;
    sought.current?.dispatchEvent(new CustomEvent("sought", { detail: false }));
    sought.current = it;
    it?.dispatchEvent(new CustomEvent("sought", { detail: true }));
  };

  const mark = useRef(() => {});
  mark.current = () => {
    if (!isOpen || !pattern) return lightOff();
    const all: Range[] = [];
    let main: Range | null = null;
    for (const it of box.current!.querySelectorAll<HTMLElement>("[data-b]")) {
      const order = Number(it.dataset.b);
      if (!find.countOf(order)) continue;
      const isNow = order === now?.order;
      const { top, bottom, height } = it.getBoundingClientRect();
      if (!isNow && (!height || bottom < -400 || top > innerHeight + 400)) continue;
      const ranges = rangesIn(it, pattern);
      all.push(...ranges);
      if (isNow) main = ranges[Math.min(now.nth, ranges.length - 1)] ?? null;
    }
    lightUp(all, main);
  };

  useLayoutEffect(() => {
    if (!spot) {
      seen.current = "";
      seek(null);
    }
    if (now && pattern && seen.current !== spot) {
      const it = box.current!.querySelector(`[data-b="${now.order}"]`);
      const ranges = it ? rangesIn(it, pattern) : [];
      const range = ranges[Math.min(now.nth, ranges.length - 1)];
      if (range && at.transcript.isPeeked(now.order)) {
        seen.current = spot;
        seek(range.startContainer.parentElement?.closest("[data-seek]") ?? null);
        const show = () => {
          reveal(range, box.current!);
          read.current?.see(range);
        };
        show();
        // What was open before closes above it, and the text of a diagram comes in its place.
        requestAnimationFrame(() => seen.current === spot && range.startContainer.isConnected && show());
        setTimeout(() => seen.current === spot && range.startContainer.isConnected && show(), 230);
      }
    }
    mark.current();
  }, [spot, pattern, count, isOpen, rows]);

  useEffect(() => {
    if (!isOpen) return;
    const it = box.current!;
    let frame = 0;
    const later = () => {
      frame ||= requestAnimationFrame(() => {
        frame = 0;
        mark.current();
      });
    };
    it.addEventListener("scroll", later, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      it.removeEventListener("scroll", later);
      lightOff();
    };
  }, [isOpen]);
  useEffect(() => () => at.find.close(), [at]);

  if (!isOpen) return null;
  return (
    <div className="glass findt in">
      <FindBar
        text={find.text} count={find.count} place={find.place} isReading={find.isReading} isCut={find.isCut} calls={find.calls}
        name="Find in this conversation" enter="above" look={(text) => find.look(text)} go={(to) => find.go(to === "above" ? 1 : -1)}
        close={() => {
          find.close();
          document.querySelector<HTMLElement>(".mdin")?.focus();
        }}
      />
    </div>
  );
}
