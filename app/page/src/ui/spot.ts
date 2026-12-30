import { type RefObject, useLayoutEffect, useRef } from "react";
import type { Spot } from "../model/files";

/** A box that scrolls and is as it was left when it comes back, with its first picture. */
export function useSpot(spot: Spot): RefObject<HTMLDivElement | null> {
  const own = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const box = own.current!;
    // An editor draws only the lines in view, and has a box of its own that scrolls to the side.
    const lines = box.querySelector<HTMLElement>(".cm-scroller");
    const wide = lines ?? box;
    let frame = 0;
    if (spot.top || spot.left) {
      // The lines get their real height a moment later.
      if (lines) lines.style.minHeight = `${spot.height}px`;
      box.scrollTop = spot.top;
      frame = requestAnimationFrame(() => {
        wide.scrollLeft = spot.left;
        frame = requestAnimationFrame(() => lines?.style.removeProperty("min-height"));
      });
    }
    // It is read while the box is there, since it is empty by the time it goes.
    const see = () => {
      Object.assign(spot, { top: box.scrollTop, left: wide.scrollLeft, height: box.scrollHeight });
    };
    box.addEventListener("scroll", see, { passive: true });
    wide.addEventListener("scroll", see, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      box.removeEventListener("scroll", see);
      wide.removeEventListener("scroll", see);
    };
  }, [spot]);
  return own;
}
