import type { PointerEvent as Press } from "react";

/** Drag the left edge of a column that is `from` wide. `set` hears each width, and `end` the last one. */
export function dragEdge(event: Press, from: number, set: (to: number) => number, end: (last: number) => void) {
  const it = event.currentTarget;
  const start = event.clientX;
  it.setPointerCapture(event.pointerId);
  let last: number | null = null;
  const move = (to: PointerEvent) => {
    last = set(from + start - to.clientX);
  };
  it.addEventListener("pointermove", move as EventListener);
  it.addEventListener("lostpointercapture", () => {
    it.removeEventListener("pointermove", move as EventListener);
    if (last !== null) end(last);
  }, { once: true });
}
