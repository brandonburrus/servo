/**
 * The scrolling of the conversation, from the canvas. It follows the end, keeps room past it until a
 * little of the last message is left at the top, and has a knob that is easy to hold.
 */
const LEAST = 56;
const HEAD = 64;

export interface Reader {
  /** Fit the room again. What the owner reads stays where it is when something above it changed. */
  fit(): void;
  toEnd(isSmooth: boolean): void;
  /** Follow the end again, unless the owner reads further up. */
  sent(): void;
  /** Hold `row` where it is while it opens or closes, also at the end. */
  keep(row: Element): void;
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
  let end = 0;
  let most = 0;
  let follows = true;
  let isMine = false;
  let isOver = false;
  let isAway = false;
  let rest: ReturnType<typeof setTimeout> | undefined;
  let anchor: { row: Element; top: number } | null = null;

  const place = () => {
    const height = box.clientHeight;
    const room = height - HEAD - 12;
    const length = Math.max(LEAST, (room * height) / (most + height));
    const y = HEAD + (most ? ((room - length) * box.scrollTop) / most : 0);
    knob.style.height = `${length}px`;
    knob.style.transform = `translateY(${y}px)`;
    knob.toggleAttribute("data-none", !most);
    const now = end - box.scrollTop > 60;
    if (now !== isAway) heard.away((isAway = now));
  };
  const to = (y: number) => {
    if (Math.abs(box.scrollTop - y) < 0.5) return;
    isMine = true;
    box.scrollTop = y;
  };
  /** WebKit does not keep what is in view in place, so the first row that is in view is held here. */
  const hold = () => {
    anchor = null;
    if (follows) return;
    const top = box.getBoundingClientRect().top + HEAD;
    const rows = column.children;
    let low = 0;
    let high = rows.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (rows[middle]!.getBoundingClientRect().bottom <= top) low = middle + 1;
      else high = middle;
    }
    const row = rows[low];
    if (row) anchor = { row, top: row.getBoundingClientRect().top };
  };
  const fit = () => {
    const height = box.clientHeight;
    const under = foot();
    const rows = column.offsetHeight - under;
    const was = box.scrollTop;
    end = Math.max(0, rows + under - height);
    most = Math.max(rows - LEAST - HEAD, end);
    past.style.height = `${Math.max(0, most + height - column.offsetHeight)}px`;
    if (follows || (was > end - 0.5 && was < end + 4)) {
      follows = true;
      to(end);
    } else {
      if (anchor?.row.isConnected) to(was + anchor.row.getBoundingClientRect().top - anchor.top);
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
    if (isMine) isMine = false;
    else {
      follows = Math.abs(box.scrollTop - end) < 4;
      wake();
    }
    hold();
    place();
    if (box.scrollTop < 1200) heard.top();
  };
  const grab = (event: PointerEvent) => {
    event.preventDefault();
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
  const over = (is: boolean) => () => {
    isOver = is;
    wake();
  };
  const enter = over(true);
  const leave = over(false);
  box.addEventListener("scroll", scrolled, { passive: true });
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
    toEnd(isSmooth) {
      follows = true;
      if (isSmooth && !matchMedia("(prefers-reduced-motion:reduce)").matches) {
        anchor = null;
        box.scrollTo({ top: end, behavior: "smooth" });
      } else fit();
    },
    sent() {
      if (box.scrollTop <= end + 4 && !isAway) {
        follows = true;
        fit();
      }
    },
    keep(row) {
      follows = false;
      anchor = { row, top: row.getBoundingClientRect().top };
    },
    stop() {
      eye.disconnect();
      clearTimeout(rest);
      box.removeEventListener("scroll", scrolled);
      knob.removeEventListener("pointerdown", grab);
      knob.removeEventListener("pointerenter", enter);
      knob.removeEventListener("pointerleave", leave);
    },
  };
}
