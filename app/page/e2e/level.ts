/**
 * What does not stand level in the page: in each button, chip, row, header, and menu, the icons and the
 * words of one line have their middles at one height. It runs in the page, so it can use nothing from outside of it.
 */
export function crooked(): string[] {
  /** How far an icon may be off its words, in points: from its middle to that of a capital letter. */
  const MOST = 0.5;
  /**
   * The same in the lines for finished work and at the end of a turn. Linux puts words of 13 points half a point higher in
   * a line of 20 than macOS does, where these icons were measured at most 0.25 points low.
   */
  const MOST_IN_WORK = 0.75;
  const WORK = ".fold,.kids,.fin";
  /** The same for the boxes of two words, or of two icons. Words of two sizes are a little apart by themselves. */
  const MOST_ALIKE = 1.25;
  /** What an icon is measured against is at most so far from it, in points. */
  const NEAR = 40;
  /** What is higher than this has more than one line, or is no row. */
  const TALL = 60;
  type Atom = { name: string; middle: number; /** As it is drawn, where `middle` is as it is laid out. */ seen: number; /** What words stand on. */ ground?: number; most: number; left: number; right: number; top: number; bottom: number; isIcon: boolean };
  const isSeen = (it: Element) => it.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && !it.closest("[inert]");
  const inView = ({ left, right, top, bottom, width, height }: DOMRect) => width > 1 && height > 1 && right > 0 && bottom > 0 && left < innerWidth && top < innerHeight;
  const pen = document.createElement("canvas").getContext("2d")!;
  /** The middle of the capital letters of a line of words, whose box starts at `top`, and what they stand on. */
  const capitals = (of: Element, top: number) => {
    const { fontStyle, fontWeight, fontSize, fontFamily } = getComputedStyle(of);
    const size = parseFloat(fontSize);
    // It answers in whole points, so a large letter says it better.
    pen.font = `${fontStyle} ${fontWeight} ${size * 100}px ${fontFamily}`;
    const { fontBoundingBoxAscent, actualBoundingBoxAscent } = pen.measureText("H");
    const ground = top + Math.round(fontBoundingBoxAscent / 100);
    return { seen: ground - actualBoundingBoxAscent / 200, ground };
  };
  const atomsOf = (root: Element): Atom[] => {
    const all: Atom[] = [];
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (it) => (it.parentElement?.closest("svg") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT));
    for (let it = walk.nextNode(); it; it = walk.nextNode()) {
      if (it instanceof SVGSVGElement) {
        const box = it.getBoundingClientRect();
        // WebKit draws an icon from a whole point on, so one of 17 points in 32 is half a point lower than its box says.
        // One that is turned is drawn where it stands.
        const { rotate, transform } = getComputedStyle(it);
        const top = rotate === "none" && transform === "none" ? Math.round(box.top) : box.top;
        if (inView(box) && isSeen(it)) all.push({ name: "an icon", middle: box.top + box.height / 2, seen: top + box.height / 2, left: box.left, right: box.right, top: box.top, bottom: box.bottom, isIcon: true, most: it.closest(WORK) ? MOST_IN_WORK : MOST });
      } else if (it instanceof Text && it.data.trim() && isSeen(it.parentElement!) && getComputedStyle(it.parentElement!).clipPath !== "inset(50%)") {
        const range = document.createRange();
        range.selectNodeContents(it);
        const boxes = [...range.getClientRects()];
        const box = range.getBoundingClientRect();
        if (boxes.length && inView(box)) all.push({ name: `"${it.data.trim().slice(0, 24)}"`, middle: box.top + box.height / 2, ...capitals(it.parentElement!, box.top), left: box.left, right: box.right, top: box.top, bottom: box.bottom, isIcon: false, most: MOST });
      }
    }
    return all;
  };
  /** Text that flows, and code, have their own lines. */
  const FLOWS = ".md,.cm-editor,.codec .ln,.paper,p,pre";
  const found = new Map<string, string>();
  for (const it of document.querySelectorAll<HTMLElement>("body *")) {
    const box = it.getBoundingClientRect();
    // Of a row that the window cuts off, a second line can be out of view.
    if (it.children.length < 2 || it.closest(FLOWS) || box.height > TALL || !inView(box) || box.bottom > innerHeight || !isSeen(it)) continue;
    const { alignItems, display } = getComputedStyle(it);
    if (/flex/.test(display) && /start|end|baseline/.test(alignItems)) continue;
    const all = atomsOf(it);
    // Icons over each other, such as the two arrows of a number, are no line.
    const atoms = all.filter((a) => !a.isIcon || !all.some((b) => b.isIcon && b !== a && a.left < b.right && b.left < a.right && (a.top >= b.bottom - 1 || b.top >= a.bottom - 1)));
    // Something with two lines of words has its icon at the first one, or between them.
    const words = atoms.filter((one) => !one.isIcon);
    if (words.some((a) => a.bottom - a.top > 30 || words.some((b) => a.bottom <= b.top + 2))) continue;
    for (const a of atoms)
      for (const b of atoms) {
        // Words of two sizes can also stand on one line.
        if (a.ground !== undefined && b.ground !== undefined && Math.abs(a.ground - b.ground) <= 0.5) continue;
        // Nobody sees half a point between an icon and words that are far from it.
        if (a.isIcon !== b.isIcon && Math.max(a.left, b.left) - Math.min(a.right, b.right) > NEAR) continue;
        const by = a.isIcon === b.isIcon ? b.middle - a.middle : b.seen - a.seen;
        if (by <= (a.isIcon === b.isIcon ? MOST_ALIKE : Math.max(a.most, b.most))) continue;
        const where = `${it.getAttribute("aria-label") ?? it.innerText.trim().replace(/\s+/g, " ").slice(0, 40)}`;
        const said = `${b.name} is ${by.toFixed(2)} lower than ${a.name}`;
        if (![...found.values()].includes(said)) found.set(`${it.tagName.toLowerCase()}.${it.className} ${where}`, said);
      }
  }
  return [...found].map(([where, said]) => `${where}: ${said}`);
}

/** The buttons in view that something else lies over, so that a click on them does nothing. It runs in the page too. */
export function covered(): string[] {
  return [...document.querySelectorAll<HTMLElement>("button:not(:disabled),[role=button]")].flatMap((it) => {
    if (!it.checkVisibility({ opacityProperty: true, visibilityProperty: true }) || it.closest("[inert],[aria-hidden=true]")) return [];
    const { left, top, width, height } = it.getBoundingClientRect();
    const [x, y] = [left + width / 2, top + height / 2];
    if (!width || !height || x < 0 || y < 0 || x > innerWidth || y > innerHeight) return [];
    // What is scrolled away is not covered.
    for (let up = it.parentElement; up; up = up.parentElement) {
      if (!/auto|scroll|hidden/.test(getComputedStyle(up).overflow)) continue;
      const box = up.getBoundingClientRect();
      if (x < box.left || x > box.right || y < box.top || y > box.bottom) return [];
    }
    const hit = document.elementFromPoint(x, y);
    // The conversation goes on under what stands at its top and its end.
    if (it.closest(".read") && hit?.closest("header,.wgtop,.dock")) return [];
    return hit && (it.contains(hit) || hit.contains(it)) ? [] : [`${it.getAttribute("aria-label") ?? it.innerText} is under ${hit?.outerHTML.slice(0, 80)}`];
  });
}

/**
 * Buttons with words that stand side by side and differ in their height, or in how round they are. Only what has a ground
 * or a border of its own shows its shape. It runs in the page too.
 */
export function unlike(): string[] {
  const isClear = (color: string) => /^transparent$|,\s*0\)$|\/\s*0\)$/.test(color);
  const all = [...document.querySelectorAll<HTMLElement>("button,a,[role=button]")].flatMap((it) => {
    const box = it.getBoundingClientRect();
    const style = getComputedStyle(it);
    const hasShape = !isClear(style.backgroundColor) || style.backgroundImage !== "none" || style.boxShadow !== "none" || (parseFloat(style.borderTopWidth) > 0 && !isClear(style.borderTopColor));
    if (!hasShape || !it.innerText?.trim() || !box.width || it.closest("[inert]") || !it.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return [];
    const round = Math.min(parseFloat(style.borderTopLeftRadius) * (style.borderTopLeftRadius.endsWith("%") ? box.height / 100 : 1), box.height / 2);
    return [{ it, box, round, name: `"${it.innerText.trim().replace(/\s+/g, " ").slice(0, 24)}"` }];
  });
  return all.flatMap((a) =>
    all.flatMap((b) => {
      const gap = b.box.left - a.box.right;
      const isBeside = gap >= 0 && gap < 32 && a.box.top < b.box.bottom && b.box.top < a.box.bottom;
      // Two groups that happen to meet, such as the top strip and the side panel, can differ.
      const isOneGroup = a.it.parentElement!.contains(b.it) || b.it.parentElement!.contains(a.it);
      if (!isBeside || !isOneGroup) return [];
      const height = Math.abs(a.box.height - b.box.height);
      if (height <= 0.5 && Math.abs(a.round - b.round) <= 0.5) return [];
      return [`${a.name} is ${a.box.height} high with corners of ${a.round}, and ${b.name} beside it ${b.box.height} with ${b.round}`];
    }));
}

/**
 * Where the space around things is uneven. In an open menu every line between its rows ends where the words begin and end,
 * its rows begin at one line, and there is as much room at its top as at its bottom. A small button in a row has the same room above, below, and
 * at its nearer side.
 */
export function uneven(): string[] {
  const found: string[] = [];
  const said = (it: Element) => (it.getAttribute("aria-label") ?? (it as HTMLElement).innerText ?? it.className).trim().replace(/\s+/g, " ").slice(0, 40);
  const isSeen = (it: Element) => it.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && it.getBoundingClientRect().height > 0;
  /** From the edge of a menu to its lines, and to what its rows begin with. */
  const [INSET, MOST] = [16, 0.6];
  for (const menu of document.querySelectorAll(".pop.on")) {
    if (!isSeen(menu) || menu.getAnimations().length) continue;
    const box = menu.getBoundingClientRect();
    for (const it of menu.querySelectorAll(".sepl")) {
      const { left, right } = it.getBoundingClientRect();
      if (!isSeen(it) || (Math.abs(left - box.left - INSET) <= MOST && Math.abs(box.right - right - INSET) <= MOST)) continue;
      found.push(`${said(menu)}: a line is ${(left - box.left).toFixed(1)} and ${(box.right - right).toFixed(1)} from the edges`);
    }
    const rows = [...menu.querySelectorAll(".opt:not(.in),.amr:not(.in)")].filter(isSeen);
    for (const it of rows) {
      const from = it.getBoundingClientRect().left + parseFloat(getComputedStyle(it).paddingLeft) - box.left;
      if (Math.abs(from - INSET) > MOST) found.push(`${said(menu)}: ${said(it)} begins ${from.toFixed(1)} from the edge`);
    }
  }
  for (const it of document.querySelectorAll(".wsh .acts .ib:last-child,.ndw:not(.mk,.uns,:has(>.ffr))>.clp,.hm>.ib,.tbx,.ffd>.ib")) {
    const own = it.getBoundingClientRect();
    const row = it.closest(".wsh,.ndw,.hm,.tmt,.ffd")!.getBoundingClientRect();
    if (!isSeen(it)) continue;
    const [top, right, bottom] = [own.top - row.top, row.right - own.right, row.bottom - own.bottom];
    if (Math.max(top, right, bottom) - Math.min(top, right, bottom) > 1) found.push(`${said(it)} has ${[top, right, bottom].map((one) => one.toFixed(1)).join(", ")} above, beside, and below it`);
  }
  return found;
}

/** Words that touch the border of the box they stand in, at its left or right. It runs in the page too. */
export function cramped(): string[] {
  const LEAST = 3;
  const isClear = (color: string) => /^transparent$|,\s*0\)$|\/\s*0\)$/.test(color);
  return [...document.querySelectorAll<HTMLElement>("body *")].flatMap((it) => {
    const style = getComputedStyle(it);
    const hasBorder = (["Left", "Right"] as const).every((side) => parseFloat(style[`border${side}Width`]) > 0 && !isClear(style[`border${side}Color`]));
    // A ring inside of the box, as nearly every border here is drawn.
    const hasRing = /0px 0px 0px [\d.]+px inset/.test(style.boxShadow);
    if (!(hasBorder || hasRing) || it.closest("[inert]") || !it.checkVisibility({ opacityProperty: true, visibilityProperty: true })) return [];
    const box = it.getBoundingClientRect();
    const walk = document.createTreeWalker(it, NodeFilter.SHOW_TEXT);
    for (let one = walk.nextNode(); one; one = walk.nextNode()) {
      if (!(one as Text).data.trim()) continue;
      // In a row that scrolls to the side, words can be anywhere.
      let up = one.parentElement!;
      while (up !== it && (up.scrollWidth <= up.clientWidth || getComputedStyle(up).overflowX === "visible")) up = up.parentElement!;
      if (up !== it) continue;
      const range = document.createRange();
      range.selectNodeContents(one);
      for (const words of range.getClientRects()) {
        // What is scrolled or cut off is not at the border.
        if (!words.width || words.right < box.left || words.left > box.right || words.right > box.right + 1 || words.left < box.left - 1) continue;
        if (words.left - box.left < LEAST || box.right - words.right < 0) return [`"${(one as Text).data.trim().slice(0, 40)}" touches the border of ${it.tagName.toLowerCase()}.${it.className}`];
      }
    }
    return [];
  });
}

/**
 * What can have the focus in the open dialog, and whose ring is cut off by something that scrolls around it. The last key has to be
 * one of the keyboard, or no ring is drawn. It runs in the page too.
 */
export function cutRings(): string[] {
  const root = [...document.querySelectorAll<HTMLElement>("dialog[open]")].at(-1);
  if (!root) return [];
  const had = document.activeElement as HTMLElement | null;
  const found: string[] = [];
  for (const it of root.querySelectorAll<HTMLElement>("button:not(:disabled),input:not(:disabled),textarea,select,a[href],[tabindex='0']")) {
    if (it.closest("[inert]") || !it.checkVisibility({ opacityProperty: true, visibilityProperty: true })) continue;
    it.focus({ preventScroll: true });
    it.scrollIntoView({ block: "nearest" });
    const style = getComputedStyle(it);
    if (!it.matches(":focus-visible") || style.outlineStyle === "none") continue;
    const by = parseFloat(style.outlineWidth) + parseFloat(style.outlineOffset);
    const own = it.getBoundingClientRect();
    if (by <= 0 || !own.width) continue;
    for (let up = it.parentElement; up && up !== root.parentElement; up = up.parentElement) {
      const { overflowX, overflowY } = getComputedStyle(up);
      if (overflowX === "visible" && overflowY === "visible") continue;
      const box = up.getBoundingClientRect();
      const [left, top] = [box.left + up.clientLeft, box.top + up.clientTop];
      const off = Math.max(left - (own.left - by), own.right + by - (left + up.clientWidth), top - (own.top - by), own.bottom + by - (top + up.clientHeight));
      if (off > 0.5) {
        found.push(`the ring of ${it.getAttribute("aria-label") ?? it.innerText?.trim().slice(0, 30) ?? it.tagName} is cut off by ${off.toFixed(1)} in ${up.tagName.toLowerCase()}.${up.className}`);
        break;
      }
    }
  }
  had?.focus({ preventScroll: true });
  return found;
}
