import { useEffect, useLayoutEffect, useRef, useState } from "react";

/** What a picture takes from its frame to the screen, since WebKit draws it in a process of its own, in milliseconds. */
const PAINTS_FOR = 60;

/** Once what was drawn last is on the screen. */
export const afterPaint = (then: () => void) => requestAnimationFrame(() => requestAnimationFrame(() => window.setTimeout(then, PAINTS_FOR)));

/**
 * Have the window appear once `isIn` says that what it shows is there, or after so many milliseconds with a sign that it loads.
 * WebKit paints nothing in a hidden window, so it is first shown see-through, and seen once `tell` hears that it is painted.
 */
export function useDrawn(tell: (isPainted: boolean) => void, isIn: boolean, waits: number) {
  const [isLate, setLate] = useState(false);
  const isOpen = useRef(false);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), waits);
    return () => clearTimeout(timer);
  }, []);
  useLayoutEffect(() => {
    if (isOpen.current || !(isIn || isLate)) return;
    isOpen.current = true;
    tell(false);
    void document.fonts.ready.then(() => afterPaint(() => tell(true)));
  });
}
