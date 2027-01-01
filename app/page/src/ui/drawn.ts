import { useLayoutEffect, useRef } from "react";

/** What a picture takes from its frame to the screen, since WebKit draws it in a process of its own, in milliseconds. */
const PAINTS_FOR = 60;

/** Once what was drawn last is on the screen. */
export const afterPaint = (then: () => void) => requestAnimationFrame(() => requestAnimationFrame(() => window.setTimeout(then, PAINTS_FOR)));

/**
 * Have the window appear with the first thing that is drawn, which can be the shape of what comes. WebKit paints nothing
 * in a hidden window, so it is first shown see-through, and seen once `tell` hears that it is painted.
 */
export function useDrawn(tell: (isPainted: boolean) => void) {
  const isOpen = useRef(false);
  useLayoutEffect(() => {
    if (isOpen.current) return;
    isOpen.current = true;
    tell(false);
    void document.fonts.ready.then(() => afterPaint(() => tell(true)));
  });
}
