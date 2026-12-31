import { type RefObject, useLayoutEffect } from "react";

/** How far a menu stands under the button that opens it, and how far from the edge of what it is drawn in. */
export const GAP = 6;
const EDGE = 8;

/** Where a button is at rest. While it is pressed it is drawn smaller. */
export function edgesOf(button: Element) {
  const { left, right, top, bottom } = button.getBoundingClientRect();
  const by = (1 / (new DOMMatrix(getComputedStyle(button).transform).a || 1) - 1) / 2;
  const [x, y] = [(right - left) * by, (bottom - top) * by];
  return { left: left - x, right: right + x, top: top - y, bottom: bottom + y };
}

/**
 * Puts `menu` under the button that opens it, with its `side` at the same line as that of the button. A button in a
 * group has it under the whole group, and where the window ends it moves up. The menu says `top: 0, left: 0` itself, and here it gets the numbers.
 */
export function useBelow(isOpen: boolean, button: () => Element | null | undefined, menu: RefObject<HTMLElement | null>, side: "left" | "right" = "right") {
  useLayoutEffect(() => {
    if (!isOpen) return;
    const place = () => {
      const it = menu.current;
      const by = button();
      const room = it?.offsetParent?.getBoundingClientRect();
      if (!it || !by || !room) return;
      const from = edgesOf(by);
      const under = edgesOf(by.closest(".cap") ?? by).bottom;
      const free = room.width - it.offsetWidth;
      const left = side === "right" ? Math.min(from.right - room.left - it.offsetWidth, free) : Math.min(from.left - room.left, free - EDGE);
      const top = Math.max(EDGE, Math.min(under + GAP, innerHeight - EDGE - it.offsetHeight));
      it.style.top = `${top - room.top}px`;
      it.style.left = `${Math.max(Math.min(EDGE, Math.max(0, free)), left)}px`;
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  });
}
