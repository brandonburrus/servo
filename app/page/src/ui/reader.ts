/**
 * The scrolling of the conversation, from the canvas. It follows the end, keeps room past it until a
 * little of the last message is left at the top, and has a knob that is easy to hold.
 */
const LEAST = 56;
const HEAD = 64;
/** How long most of the way to the end takes, in milliseconds. */
const GLIDE = 90;

export interface Reader {
  /** Fit the room again. What the owner reads stays where it is when something above it changed. */
  fit(): void;
  toEnd(): void;
  /** Bring `it` into view, away from the edges, when it is not. The way there is one step. */
  see(it: { getBoundingClientRect(): DOMRect }): void;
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
  /** Where this put the scrolling last. Anywhere else, the owner did. */
  let mine = 0;
  let frame = 0;
  let width = 0;
  let view = 0;
  let first: Element | null = null;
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
  /** Go to the end over some frames. What comes meanwhile only moves the end. */
  const glide = () => {
    if (frame) return;
    if (matchMedia("(prefers-reduced-motion:reduce)").matches) return to(end);
    let y = box.scrollTop;
    let last = performance.now();
    const step = (now: number) => {
      frame = 0;
      if (!follows) return;
      // The browser moves it when what is above gets shorter.
      if (Math.abs(box.scrollTop - y) > 1.5) y = box.scrollTop;
      y += (end - y) * (1 - Math.exp(-Math.max(0, now - last) / GLIDE));
      last = now;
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
    const old = end;
    // Only what comes at the end glides. Another width or an older page moves everything at once.
    const isSame = width === column.offsetWidth && view === height && first === column.firstElementChild;
    first = column.firstElementChild;
    width = column.offsetWidth;
    view = height;
    end = Math.max(0, rows + under - height);
    most = Math.max(rows - LEAST - HEAD, end);
    past.style.height = `${Math.max(0, most + height - column.offsetHeight)}px`;
    // In the room past the end it stays, until what is said reaches the end of the window.
    if (follows || (was > end - 0.5 && was < end + 4) || (was > old && was <= end)) {
      follows = true;
      if (isSame) glide();
      else to(end);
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
    if (Math.abs(box.scrollTop - mine) > 1) {
      mine = box.scrollTop;
      follows = Math.abs(box.scrollTop - end) < 4;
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
    if (event.deltaY >= 0 || box.scrollTop <= 0) return;
    const inner = (event.target as Element).closest(".scroll");
    if (inner !== box && inner && inner.scrollTop > 0) return;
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
    keep(row) {
      follows = false;
      halt();
      anchor = { row, top: row.getBoundingClientRect().top };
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
