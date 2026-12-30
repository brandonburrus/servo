/**
 * What does not stand level in the page: in each button, chip, row, header, and menu, the icons and the
 * words of one line have their middles at one height. It runs in the page, so it can use nothing from outside of it.
 */
export function crooked(): string[] {
  /** How far a middle may be off, in points. The words of two sizes are a little apart by themselves. */
  const MOST = 1.25;
  /** What is higher than this has more than one line, or is no row. */
  const TALL = 60;
  type Atom = { name: string; middle: number; left: number; right: number; top: number; bottom: number; isIcon: boolean };
  const isSeen = (it: Element) => it.checkVisibility({ opacityProperty: true, visibilityProperty: true }) && !it.closest("[inert]");
  const inView = ({ left, right, top, bottom, width, height }: DOMRect) => width > 1 && height > 1 && right > 0 && bottom > 0 && left < innerWidth && top < innerHeight;
  const atomsOf = (root: Element): Atom[] => {
    const all: Atom[] = [];
    const walk = document.createTreeWalker(root, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, (it) => (it.parentElement?.closest("svg") ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT));
    for (let it = walk.nextNode(); it; it = walk.nextNode()) {
      if (it instanceof SVGSVGElement) {
        const box = it.getBoundingClientRect();
        if (inView(box) && isSeen(it)) all.push({ name: "an icon", middle: box.top + box.height / 2, left: box.left, right: box.right, top: box.top, bottom: box.bottom, isIcon: true });
      } else if (it instanceof Text && it.data.trim() && isSeen(it.parentElement!)) {
        const range = document.createRange();
        range.selectNodeContents(it);
        const boxes = [...range.getClientRects()];
        const box = range.getBoundingClientRect();
        if (boxes.length && inView(box)) all.push({ name: `"${it.data.trim().slice(0, 24)}"`, middle: box.top + box.height / 2, left: box.left, right: box.right, top: box.top, bottom: box.bottom, isIcon: false });
      }
    }
    return all;
  };
  /** Text that flows, and code, have their own lines. */
  const FLOWS = ".md,.cm-editor,.codec .ln,.paper,p,pre";
  const found = new Map<string, string>();
  for (const it of document.querySelectorAll<HTMLElement>("body *")) {
    const box = it.getBoundingClientRect();
    if (it.children.length < 2 || it.closest(FLOWS) || box.height > TALL || !inView(box) || !isSeen(it)) continue;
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
        if (b.middle - a.middle <= MOST) continue;
        const where = `${it.getAttribute("aria-label") ?? it.innerText.trim().replace(/\s+/g, " ").slice(0, 40)}`;
        const said = `${b.name} is ${(b.middle - a.middle).toFixed(1)} lower than ${a.name}`;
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
    if (it.closest(".read") && hit?.closest("header,.dock")) return [];
    return hit && (it.contains(hit) || hit.contains(it)) ? [] : [`${it.getAttribute("aria-label") ?? it.innerText} is under ${hit?.outerHTML.slice(0, 80)}`];
  });
}
