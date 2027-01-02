import { useEffect } from "react";
import type { Looks } from "../model/look";
import { isCommand } from "../model/system";

/** How large the window is zoomed where `it` is. A page over the window is not: its places are in the window's own points. */
export const zoomAt = (it: Element) => Number(getComputedStyle(it).getPropertyValue("--zoom")) || 1;

/** `⌘=` zooms in like `⌘+`, which is on the same key of many keyboards. The menu only knows the sign. */
export function useZoomKey(looks: Looks) {
  useEffect(() => {
    const press = (event: KeyboardEvent) => {
      if (!looks.hasZoom || event.key !== "=" || !isCommand(event) || (event.metaKey && event.ctrlKey) || event.altKey) return;
      event.preventDefault();
      looks.zoom("zoom-in");
    };
    window.addEventListener("keydown", press, true);
    return () => window.removeEventListener("keydown", press, true);
  }, [looks]);
}
