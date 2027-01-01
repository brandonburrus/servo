/**
 * Slides what stands between the sides when one of them opens or closes, so that it goes with the edge that moves.
 * The conversation is laid out once, before it moves: a long one takes too long for each frame. What is small
 * is laid out as the room grows.
 */

/** The side panel, which slides by itself when it opens or closes. */
const PANEL = ".slot.panel:not(.shut)>.pane:not(.hid)";
/** They reach from one side to the other, and little is in them. */
const SMALL = ".dock,.foot,.wgtop";
/** A question of Servo's or a menu finds its place by itself. */
const APART = "header,.pop,.veil,dialog";

const TIMES = { id: "slip", duration: 280, easing: "cubic-bezier(.32,.72,0,1)" };
/** Further than this, what is read does not glide up or down. */
const FAR = 160;
/** Under the header what is read has faded out. */
const HEAD = 64;

interface Spot {
  left: number;
  right: number;
  /** The row that is read first, and where it was. */
  row?: Element | undefined;
  top?: number;
}
export type Spots = Map<Element, Spot>;

/** What is drawn in the middle, whatever it is wrapped in. */
const within = (it: Element): Element[] =>
  [...it.children].flatMap((one) => (getComputedStyle(one).display === "contents" ? within(one) : one.matches(APART) ? [] : [one]));

const columnOf = (read: Element) => read.querySelector(":scope>.col") ?? read;
const inView = (row: Element) => {
  const { top, bottom } = row.getBoundingClientRect();
  return bottom > HEAD && top < innerHeight;
};
/** The messages of the owner stand at the right of the column. */
const ownRows = (read: Element) => [...columnOf(read).querySelectorAll(":scope>.mew")].filter(inView);
const spotOf = (it: Element): Spot => {
  const { left, right } = it.getBoundingClientRect();
  return { left, right };
};
/** What `.col` is between two sides: as wide as they let it be, up to this, and in the middle. */
const WIDEST = 868;
const columnIn = ({ left, right }: Spot): Spot => {
  const free = Math.max(0, right - left - WIDEST) / 2;
  return { left: left + free, right: right - free };
};

/** Where everything is now, also while it still moves. */
export function places(): Spots {
  const main = document.querySelector("main");
  const all: Spots = new Map();
  for (const it of [...(main ? [...within(main), ...main.querySelectorAll(":scope>header>*")] : []), ...document.querySelectorAll(PANEL)]) all.set(it, spotOf(it));
  const read = main?.querySelector(".read");
  if (!read) return all;
  const row = [...columnOf(read).children].find(inView);
  // The message field goes with the sides, also while they move.
  const field = main!.querySelector(".dock");
  all.set(read, { ...spotOf(field ?? read), row, ...(row ? { top: row.getBoundingClientRect().top } : {}) });
  for (const it of ownRows(read)) all.set(it, spotOf(it));
  return all;
}

/** How many steps the way has where it is no straight one. */
const STEPS = 12;
/** `x` is how far off it is at each part of the way, from 0 to 1. */
const goes = (it: Element, x: (part: number) => number, y = 0) => {
  if ([0, 0.5].every((part) => Math.abs(x(part)) < 0.5) && Math.abs(y) < 0.5) return;
  it.animate(Array.from({ length: STEPS + 1 }, (_, n) => ({ transform: `translate(${x(n / STEPS)}px,${y * (1 - n / STEPS)}px)` })), TIMES);
};
const slides = (it: Element, x: number) => goes(it, (part) => x * (1 - part));

/** Whether all has its new place and nothing moves there yet, for who tells where something is. That lasts until the frame is drawn. */
export let isSetOff = false;

/**
 * Called once the sides have their new room. Other lines of text have another height, so where all is now is known only
 * once the reader has scrolled. That is after this and before the frame is drawn, as is what an observer hears.
 */
export function slip(from: Spots) {
  const main = document.querySelector("main");
  if (!main || matchMedia("(prefers-reduced-motion:reduce)").matches) return;
  // A long conversation takes its time to be laid out. The sides wait for that, or they would be there before it moves.
  const sides = [...document.querySelectorAll(".slot>*")].flatMap((it) => it.getAnimations().filter((one) => one instanceof CSSTransition));
  for (const it of sides) it.pause();
  isSetOff = true;
  const eye = new ResizeObserver(() => {
    eye.disconnect();
    isSetOff = false;
    try {
      moves(from, main);
    } finally {
      for (const it of sides) if (it.playState === "paused") it.play();
    }
  });
  eye.observe(main);
}

function moves(from: Spots, main: Element) {
  for (const it of from.keys()) for (const one of it.getAnimations()) if (one.id === "slip") one.cancel();
  const middle = main.getBoundingClientRect().left + main.clientWidth / 2;
  const all: (() => void)[] = [];
  for (const [it, was] of from) {
    // The button that opened the panel is gone with it, and the owner's messages go with the text.
    if (!it.isConnected || it.matches(".mew")) continue;
    const now = spotOf(it);
    const [left, right] = [was.left - now.left, was.right - now.right];
    if (it.matches(".pane")) {
      if (it.matches(PANEL)) all.push(() => slides(it, right));
    } else if (it.matches(".read")) {
      // It stands where the message field does at each moment. What it is too wide for lies under the side that still moves.
      const up = was.row?.isConnected ? was.top! - was.row.getBoundingClientRect().top : 0;
      const end = columnIn(now);
      const at = (part: number) => columnIn({ left: now.left + left * (1 - part), right: now.right + right * (1 - part) });
      all.push(() => goes(it, (part) => at(part).left - end.left, Math.abs(up) < FAR ? up : 0));
      for (const own of ownRows(it)) if (from.has(own)) all.push(() => goes(own, (part) => at(part).right - end.right - (at(part).left - end.left)));
    } else if (it.matches(SMALL)) {
      const end = getComputedStyle(it);
      const [l, r] = [end.left, end.right];
      if (Math.abs(left) >= 0.5 || Math.abs(right) >= 0.5)
        all.push(() => it.animate([{ left: `calc(${l} + ${left}px)`, right: `calc(${r} - ${right}px)` }, { left: l, right: r }], TIMES));
    // What follows the gap in the header goes with the right side.
    } else if (it.parentElement!.matches("header")) all.push(() => slides(it, now.left > middle ? right : left));
    else all.push(() => slides(it, (left + right) / 2));
  }
  // All is measured before anything moves, so it is laid out once.
  for (const move of all) move();
}
