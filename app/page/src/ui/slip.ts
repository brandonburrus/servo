/** Slides what stands beside the sidebar, or beside a side question, to its new place. Its layout changes once, before it moves. */
const PARTS = "main>header>:not(:first-child),main>.read,main>.dock,main>.page";

/** The side panel, which slides by itself when it opens or closes. */
const PANEL = ".slot.panel:not(.shut)>.pane:not(.hid)";

/** The header's parts are held by their left end, the panel by its right one, and the rest by their middle. */
const placeOf = (part: Element) => {
  const it = part.getBoundingClientRect();
  if (part.matches(".pane")) return it.right;
  return part.parentElement!.matches("header") ? it.left : it.left + it.width / 2;
};

/** Where everything is now, also while it still moves. */
export const places = () => new Map([...document.querySelectorAll(`${PARTS},${PANEL}`)].map((it) => [it, placeOf(it)]));

export function slip(from: Map<Element, number>) {
  if (matchMedia("(prefers-reduced-motion:reduce)").matches) return;
  for (const [part, was] of from) {
    for (const it of part.getAnimations()) if (it.id === "slip") it.cancel();
    // The button that opened the panel is gone with it.
    if (!part.isConnected || (part.matches(".pane") && !part.matches(PANEL))) continue;
    const way = was - placeOf(part);
    if (Math.abs(way) < 0.5) continue;
    part.animate([{ transform: `translateX(${way}px)` }, { transform: "none" }], {
      id: "slip", duration: 280, easing: "cubic-bezier(.32,.72,0,1)",
    });
  }
}
