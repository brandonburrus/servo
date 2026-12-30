import { type RefObject, useLayoutEffect, useRef } from "react";
import type { FindInFile } from "../model/find-in-file";
import { useStore } from "../model/store";
import { FindBar } from "./FindBar";

/** How much more room there is over the text while the bar lies on it. `.fnr` has it too. */
export const ROOM = 44;

/** The bar over the text at its top right. It stands right before the box with the text. */
export function FindInText({ find, done }: {
  find: FindInFile;
  /** Gives the keyboard back to the text. */
  done?: (() => void) | undefined;
}) {
  const { isOpen, text, count, now, calls } = useStore(find);
  if (!isOpen) return null;
  return (
    <div className="findf">
      <div className="glass in">
        <FindBar
          text={text} count={count} place={count ? now + 1 : 0} isReading={false} calls={calls} name="Find in this file" enter="below"
          look={(it) => find.look(it)} go={(to) => find.go(to === "below" ? 1 : -1)}
          close={() => {
            find.close();
            done?.();
          }}
        />
      </div>
    </div>
  );
}

/** What a view does for the search in it. Where something is counts from the top of the text, in any unit. */
export interface Sought<Hit> {
  /** Every place that `pattern` finds, in order. */
  all: (pattern: RegExp) => Hit[];
  /** Where `hit` is, and where what is in view begins. */
  at: (hit: Hit) => number;
  top: () => number;
  /** Mark `hits`, and the one at `now` more than the others. */
  mark: (hits: Hit[], now: number) => void;
  show: (hit: Hit) => void;
}

/**
 * Look for `find` in a view that scrolls in `box`. `stamp` changes with the text. Another text begins at its first
 * place, and typing looks from where the view was or from the one that was gone to last. Other
 * words look from the one that is shown.
 */
export function useSought<Hit>(find: FindInFile, box: RefObject<HTMLElement | null>, stamp: unknown, view: Sought<Hit>) {
  const { isOpen, pattern, goes } = useStore(find);
  const was = useRef<{ goes: number; text: string; at: number; hit: number } | null>(null);
  const hits = useRef<Hit[]>([]);
  // The text stays where it is when the room over it comes and goes.
  const hadRoom = useRef(isOpen);
  useLayoutEffect(() => {
    if (hadRoom.current === isOpen) return;
    hadRoom.current = isOpen;
    box.current!.scrollTop += isOpen ? ROOM : -ROOM;
  }, [isOpen]);
  const isFirst = useRef(isOpen);
  useLayoutEffect(() => {
    if (!isOpen || !pattern) {
      was.current = null;
      hits.current = [];
      isFirst.current = false;
      return view.mark([], 0);
    }
    const all = view.all(pattern);
    const before = was.current;
    let now = find.now;
    const isTyped = !before || before.text !== find.text;
    const goesOn = before && (find.text.startsWith(before.text) || before.text.startsWith(find.text));
    const from = before ? (goesOn ? before.at : before.hit) : isFirst.current ? -Infinity : view.top();
    if (isTyped || before.goes === goes) {
      now = Math.max(0, all.findIndex((it) => view.at(it) >= from));
    }
    now = Math.min(now, Math.max(0, all.length - 1));
    const hit = all[now];
    isFirst.current = false;
    hits.current = all;
    // While the owner types, each letter looks from where they began.
    const at = hit === undefined ? from : view.at(hit);
    was.current = { goes, text: find.text, at: isTyped ? from : at, hit: at };
    find.tells(all.length, now);
    view.mark(all, now);
    if (hit !== undefined && before?.goes !== goes) view.show(hit);
  }, [isOpen, pattern, goes, stamp]);
  useLayoutEffect(() => () => view.mark([], 0), []);
  return hits;
}

/** Bring what is at `rect` into view in `box`, clear of the bar, and to the side in what scrolls there. */
export function bringUp(rect: DOMRect, box: HTMLElement) {
  const seen = box.getBoundingClientRect();
  // The app can be zoomed, and then a point of the screen is another one of the page.
  const scale = seen.height / box.offsetHeight || 1;
  if (rect.top < seen.top + (ROOM + 8) * scale || rect.bottom > seen.bottom - 24 * scale) box.scrollTop += (rect.top - seen.top) / scale - box.clientHeight / 3;
}
export function bringAcross(rect: DOMRect, wide: HTMLElement, left = 0) {
  const seen = wide.getBoundingClientRect();
  const scale = seen.width / wide.offsetWidth || 1;
  if (rect.left < seen.left + left * scale || rect.right > seen.right - 20 * scale) wide.scrollLeft += (rect.left - seen.left) / scale - left - (wide.clientWidth - left) / 3;
}
