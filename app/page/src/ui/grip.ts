import type { PointerEvent as Press } from "react";

/** Comes after any edge was let go. */
export const DRAGGED = "dragged";

/** Drag the left edge of a column that is `from` wide, or the right one with `isEnd`. `set` hears each width, and `end` the last one. */
export function dragEdge(event: Press, from: number, set: (to: number) => number, end: (last: number) => void, isEnd = false) {
  const it = event.currentTarget;
  const start = event.clientX;
  it.setPointerCapture(event.pointerId);
  // The column is where the pointer is, and does not come after it.
  document.documentElement.classList.add("drag");
  let last: number | null = null;
  const move = (to: PointerEvent) => {
    last = set(from + (isEnd ? to.clientX - start : start - to.clientX));
  };
  it.addEventListener("pointermove", move as EventListener);
  it.addEventListener("lostpointercapture", () => {
    it.removeEventListener("pointermove", move as EventListener);
    document.documentElement.classList.remove("drag");
    if (last !== null) end(last);
    window.dispatchEvent(new Event(DRAGGED));
  }, { once: true });
}
