/**
 * Runs in the page. Texts of two words or more that begin a line of their own with a small letter. One word can be a name, such
 * as `main`, and what is set in the font for code is somebody's code.
 */
export function small(): string[] {
  const out = new Set<string>();
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT);
  while (walk.nextNode()) {
    const text = walk.currentNode.textContent!.trim();
    const own = walk.currentNode.parentElement!;
    if (!/^[a-z]+(['’-][a-z]+)*[,:;]? \S/.test(text) || own.closest("svg,style,script,.md,.me,.textLayer,[contenteditable],[aria-hidden]") || !own.offsetParent) continue;
    if (/mono/i.test(getComputedStyle(own).fontFamily)) continue;
    const words = document.createRange();
    words.selectNodeContents(walk.currentNode);
    const at = words.getClientRects()[0]!;
    // Not after other words of its line, wherever they are in the tree.
    let isFirst = true;
    for (let it: Node = walk.currentNode, up = 0; up < 4 && it.parentNode && isFirst; it = it.parentNode, up += 1)
      for (let before = it.previousSibling; before; before = before.previousSibling) {
        if (!before.textContent!.trim()) continue;
        words.selectNodeContents(before);
        if ([...words.getClientRects()].some((box) => box.top < at.bottom - 2 && box.bottom > at.top + 2 && box.left < at.left)) isFirst = false;
      }
    if (isFirst) out.add(text.slice(0, 70));
  }
  return [...out];
}
