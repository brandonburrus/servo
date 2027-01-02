/**
 * The scrolling of the conversation, from the canvas. It follows the end, keeps room past it until a
 * little of the last message is left at the top, and has a knob that is easy to hold.
 */
const LEAST = 56;
const HEAD = 64;
/** How hard the end pulls, for each millisecond. It is there after about 5 / PULL. */
const PULL = 0.014;
/** How long a row may take to open, in milliseconds. */
const OPENS = 400;
/** The same for a view of an MCP server, which says how high it is once its page is there. */
export const VIEW_OPENS = 10_000;
/** How long a conversation may take to find its height after its first rows, in milliseconds. */
const SETTLES = 1000;
/** How long after its last turn the wheel still has the scrolling, in milliseconds. A trackpad begins with a point or two. */
const HOLDS = 200;

export interface Reader {
  /** Fit the room again. What the owner reads stays where it is when something above it changed. */
  fit(): void;
  toEnd(): void;
  /** Bring `it` into view, away from the edges, when it is not. The way there is one step. */
  see(it: { getBoundingClientRect(): DOMRect }): void;
  /** Hold `row` where it is while it opens or closes, also at the end. */
  keep(row: Element, ms?: number): void;
  readonly isAway: boolean;
  stop(): void;
}

/** `box` holds the column and the room past it. `knob` is beside it, and `foot` says what covers its end. */
export function reader(
  box: HTMLElement, knob: HTMLElement, foot: () => number,
  heard: { away: (isAway: boolean) => void; top: () => void },
): Reader {
  const column = box.firstElementChild as HTMLElement;
  const past = column.nextElementSibling as HTMLElement;
  /** Where the last row stands right above what covers the end. */
  let last = 0;
  /**
   * Where it follows to, which only grows. When a command goes into its fold or a card closes there is less at the
   * end, and what is read would come down again. So it stays, and what comes next fills the place.
   */
  let end = 0;
  let most = 0;
  let follows = true;
  /** Where this put the scrolling last. Anywhere else, the owner did. */
  let mine = 0;
  let frame = 0;
  let covered = 0;
  let width = 0;
  let view = 0;
  /** Until when a row that opens or closes is held, also where the view would follow the end. */
  let kept = 0;
  /** Until when the conversation is still being opened. It is simply at its end then, and does not go there. */
  let settled = Infinity;
  let isOver = false;
  let isAway = false;
  let rest: ReturnType<typeof setTimeout> | undefined;
  /** What is held in place while more comes, and where it stands in the column. Where it stands in the window says nothing: that changes with each turn of the wheel. */
  let anchor: { row: Element; at: number; scrolled: number } | null = null;
  /** When the owner last went up with the wheel. */
  let turnedUp = -Infinity;
  /** While it follows, the first row in view and the last row, and where they stand in the column. */
  let seen: { row: HTMLElement; at: number }[] = [];

  const placeOf = (row: Element) => row.getBoundingClientRect().top - box.getBoundingClientRect().top + box.scrollTop;
  const goesUp = () => performance.now() - turnedUp < HOLDS;
  const place = () => {
    const height = box.clientHeight;
    const room = height - HEAD - 12;
    const length = Math.max(LEAST, (room * height) / (most + height));
    const y = HEAD + (most ? ((room - length) * box.scrollTop) / most : 0);
    knob.style.height = `${length}px`;
    knob.style.transform = `translateY(${y}px)`;
    knob.toggleAttribute("data-none", !most);
    const now = !follows && end - box.scrollTop > 60;
    if (now !== isAway) heard.away((isAway = now));
  };
  const to = (y: number) => {
    if (Math.abs(box.scrollTop - y) >= 0.5) box.scrollTop = y;
    mine = box.scrollTop;
  };
  const halt = () => {
    cancelAnimationFrame(frame);
    frame = 0;
  };
  /**
   * Go to the end over some frames. What comes meanwhile only moves the end: the speed goes on from what it was, or
   * each new line of a reply would be a jolt.
   */
  const glide = () => {
    if (frame) return;
    if (matchMedia("(prefers-reduced-motion:reduce)").matches) return to(end);
    let y = box.scrollTop;
    let speed = 0;
    let before = performance.now();
    const step = (now: number) => {
      frame = 0;
      if (!follows) return;
      // The browser moves it when what is above gets shorter.
      if (Math.abs(box.scrollTop - y) > 1.5) y = box.scrollTop;
      const time = Math.max(0, now - before);
      const off = y - end;
      const fades = Math.exp(-PULL * time);
      const push = speed + PULL * off;
      speed = (speed - PULL * push * time) * fades;
      const next = end + (off + push * time) * fades;
      // What was moved along meanwhile can be too fast for what is left of the way.
      y = off < 0 ? Math.min(next, end) : next;
      before = now;
      if (Math.abs(end - y) < 0.5) return to(end);
      box.scrollTop = y;
      mine = box.scrollTop;
      frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
  };
  /** WebKit does not keep what is in view in place, so the first row that is in view is held here. */
  const hold = () => {
    anchor = null;
    const top = box.getBoundingClientRect().top + HEAD;
    const rows = column.children;
    let low = 0;
    let high = rows.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (rows[middle]!.getBoundingClientRect().bottom <= top) low = middle + 1;
      else high = middle;
    }
    const row = rows[low] as HTMLElement | undefined;
    const end = column.lastElementChild as HTMLElement | null;
    seen = follows && row && end ? [row, end].map((it) => ({ row: it, at: it.offsetTop })) : [];
    if (row && !follows) anchor = { row, at: placeOf(row), scrolled: box.scrollTop };
  };
  /** How far what is read was pushed: all of it by what is above the window, or its end by a row in the middle. */
  const pushed = () => {
    const [top = 0, end = 0] = seen.map((it) => (it.row.isConnected ? it.row.offsetTop - it.at : 0));
    return Math.max(top, end);
  };
  const fit = () => {
    const height = box.clientHeight;
    const under = foot();
    const rows = column.offsetHeight;
    const was = box.scrollTop;
    const isCut = was > box.scrollHeight - height - 1;
    const old = last;
    // Only what comes at the end glides. Another width moves everything at once, and so does what is there at first.
    if (settled === Infinity && column.lastElementChild) settled = performance.now() + SETTLES;
    const isResized = width !== column.offsetWidth || view !== height || performance.now() < settled;
    width = column.offsetWidth;
    view = height;
    last = Math.max(0, rows + under - height);
    most = Math.max(rows - LEAST - HEAD, last);
    past.style.height = `${most + height - rows}px`;
    // What covers the end moves already, such as a card that opens, so the text goes with it and is never under it.
    const lifted = Math.max(0, under - covered);
    covered = under;
    // In the room past the end it stays, until what is said reaches the end of the window.
    const isKept = performance.now() < kept;
    if (follows || (!isKept && !goesUp() && ((was > last - 0.5 && was < last + 4) || (was > old && was <= last)))) {
      const by = isResized ? 0 : pushed();
      end = follows && !isResized ? Math.min(Math.max(last, end + by), most) : last;
      follows = true;
      if (isResized) to(end);
      else {
        if (by || lifted) to(Math.max(was, Math.min(was + by + lifted, end)));
        glide();
      }
    } else {
      end = last;
      const by = anchor?.row.isConnected ? placeOf(anchor.row) - anchor.at : 0;
      // Nothing is written where nothing moved: that would stop a scroll that still runs out.
      // The browser moves it itself when there is less than before, which is a part of `by`.
      if (Math.abs(by) >= 0.5) to((isCut ? Math.max(was, anchor!.scrolled) : was) + by);
      if (box.scrollTop > most) to(most);
    }
    hold();
    place();
  };
  const wake = () => {
    knob.setAttribute("data-on", "");
    clearTimeout(rest);
    rest = setTimeout(() => {
      if (!isOver) knob.removeAttribute("data-on");
    }, 1400);
  };
  const scrolled = () => {
    if (Math.abs(box.scrollTop - mine) > 1) {
      mine = box.scrollTop;
      end = last;
      follows = !goesUp() && Math.abs(box.scrollTop - end) < 4;
      wake();
    }
    hold();
    place();
    if (box.scrollTop < 1200) heard.top();
  };
  const grab = (event: PointerEvent) => {
    event.preventDefault();
    follows = false;
    halt();
    knob.setPointerCapture(event.pointerId);
    const from = event.clientY;
    const was = box.scrollTop;
    const move = (now: PointerEvent) => {
      const room = box.clientHeight - HEAD - 12 - knob.offsetHeight;
      box.scrollTop = was + ((now.clientY - from) * most) / room;
    };
    knob.addEventListener("pointermove", move);
    knob.addEventListener("lostpointercapture", () => knob.removeEventListener("pointermove", move), { once: true });
  };
  /** The owner goes up, also while it glides. */
  const turned = (event: WheelEvent) => {
    if (event.deltaY > 0) turnedUp = -Infinity;
    if (event.deltaY >= 0 || box.scrollTop <= 0) return;
    const inner = (event.target as Element).closest(".scroll");
    if (inner !== box && inner && inner.scrollTop > 0) return;
    turnedUp = performance.now();
    follows = false;
    halt();
  };
  const over = (is: boolean) => () => {
    isOver = is;
    wake();
  };
  const enter = over(true);
  const leave = over(false);
  box.addEventListener("scroll", scrolled, { passive: true });
  box.addEventListener("wheel", turned, { passive: true });
  knob.addEventListener("pointerdown", grab);
  knob.addEventListener("pointerenter", enter);
  knob.addEventListener("pointerleave", leave);
  const eye = new ResizeObserver(fit);
  eye.observe(box);
  eye.observe(column);
  fit();
  return {
    fit,
    get isAway() {
      return isAway;
    },
    toEnd() {
      follows = true;
      turnedUp = -Infinity;
      end = last;
      fit();
    },
    see(it) {
      follows = false;
      halt();
      const at = it.getBoundingClientRect();
      const view = box.getBoundingClientRect();
      const height = view.height - foot();
      if (at.top < view.top + HEAD + 50 || at.bottom > view.top + height) to(box.scrollTop + at.top - view.top - height * 0.4);
      hold();
      place();
    },
    keep(row, ms = OPENS) {
      follows = false;
      kept = performance.now() + ms;
      halt();
      anchor = { row, at: placeOf(row), scrolled: box.scrollTop };
    },
    stop() {
      eye.disconnect();
      clearTimeout(rest);
      halt();
      box.removeEventListener("scroll", scrolled);
      box.removeEventListener("wheel", turned);
      knob.removeEventListener("pointerdown", grab);
      knob.removeEventListener("pointerenter", enter);
      knob.removeEventListener("pointerleave", leave);
    },
  };
}
