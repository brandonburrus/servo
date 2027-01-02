/** Marks what a search found on the page, without a change to what is drawn. */

const SKIPPED = ".mk,.cbh,legend,.t,.tx,.ib,.cbs,.cbm,.dsay,.dsh,.sgn,.dfc,.ln>.n,.ln>.k,.sch,.scv,.sab,.crs,.ppr,.fmi,.fml,.fmw,.tbc,.lb,svg,sup";
const INLINE = new Set(["inline", "inline-block", "contents"]);

/** Every place in `element` that `pattern` finds, read as `saidIn` reads a block. */
export function rangesIn(element: Element, pattern: RegExp): Range[] {
  let text = "";
  const nodes: { node: Text; from: number }[] = [];
  const add = (node: Node) => {
    if (node.nodeType === Node.TEXT_NODE) {
      nodes.push({ node: node as Text, from: text.length });
      text += (node as Text).data;
      return;
    }
    if (!(node instanceof Element) || node.matches(SKIPPED)) return;
    if (node.localName === "br") return void (text += "\n");
    const isApart = !INLINE.has(getComputedStyle(node).display);
    if (isApart) text += "\0";
    node.childNodes.forEach(add);
    if (isApart) text += "\0";
  };
  add(element);
  const placeOf = (at: number, isEnd: boolean): [Text, number] => {
    let low = 0;
    let high = nodes.length - 1;
    while (low < high) {
      const middle = (low + high + 1) >> 1;
      if (isEnd ? nodes[middle]!.from < at : nodes[middle]!.from <= at) low = middle;
      else high = middle - 1;
    }
    const it = nodes[low]!;
    return [it.node, Math.min(at - it.from, it.node.length)];
  };
  return [...text.matchAll(pattern)].map((it) => {
    const range = document.createRange();
    range.setStart(...placeOf(it.index, false));
    range.setEnd(...placeOf(it.index + it[0].length, true));
    return range;
  });
}

/** Light up `all`, and `now` more than the others. The side panel has its own `where`, beside the conversation. */
export function lightUp(all: Range[], now: Range | null, where: "" | "file-" = "") {
  if (!("highlights" in CSS)) return;
  CSS.highlights.set(`${where}found`, new Highlight(...all.filter((it) => it !== now)));
  CSS.highlights.set(`${where}found-now`, new Highlight(...(now ? [now] : [])));
}
export const lightOff = () => lightUp([], null);

/** The folded part that hides `range`, the outermost when one is in another. */
export function foldOver(range: Range, outer: Element): HTMLDetailsElement | null {
  let found: HTMLDetailsElement | null = null;
  let from: Element | null = null;
  for (let it = range.startContainer.parentElement; it && it !== outer; from = it, it = it.parentElement) {
    if (it instanceof HTMLDetailsElement && !it.open && from?.localName !== "summary") found = it;
  }
  return found;
}

/** Bring `range` into view in the boxes between it and `outer`, which scroll on their own. */
export function reveal(range: Range, outer: Element) {
  for (let it = range.startContainer.parentElement; it && it !== outer; it = it.parentElement) {
    if (it.scrollHeight <= it.clientHeight || !it.matches(".scroll")) continue;
    const box = it.getBoundingClientRect();
    const at = range.getBoundingClientRect();
    if (at.top < box.top + 30 || at.bottom > box.bottom - 30) it.scrollTop += at.top - box.top - box.height * 0.4;
    if (at.left < box.left + 20 || at.right > box.right - 20) it.scrollLeft += at.left - box.left - box.width * 0.4;
  }
}
