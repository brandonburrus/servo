/**
 * What runs in a page, in a world of its own: it sees the page's elements, and the page's scripts see
 * nothing of it. It is sent as text, so it uses nothing from outside.
 */
function inside() {
  const SECRET = /(^|\s)(current-password|new-password|one-time-code|cc-(number|csc|exp|exp-month|exp-year))(\s|$)/i;
  /** Fields that were for a password once stay so when a button shows what is in them. */
  const were = new WeakSet<Element>();
  let changedAt = performance.now();
  const watch = new MutationObserver((all) => {
    changedAt = performance.now();
    for (const it of all) if (it.oldValue?.toLowerCase() === "password") were.add(it.target as Element);
  });
  watch.observe(document, { subtree: true, childList: true, characterData: true, attributes: true, attributeOldValue: true });

  const isSecret = (it: Element | null): boolean => {
    if (!it) return false;
    if ((it as HTMLInputElement).type === "password") were.add(it);
    return were.has(it) || SECRET.test(it.getAttribute("autocomplete") ?? "");
  };
  const focused = () => {
    let it = document.activeElement;
    while (it?.shadowRoot?.activeElement) it = it.shadowRoot.activeElement;
    return it;
  };
  const isField = (it: Element): it is HTMLInputElement | HTMLTextAreaElement => /^(INPUT|TEXTAREA)$/.test(it.tagName);
  return {
    isSecret,
    isFocusSecret: () => document.hasFocus() && isSecret(focused()),
    /** How long nothing changed, in milliseconds. */
    quiet: () => performance.now() - changedAt,
    isThere: (it: Element) => it.isConnected,
    /** Put the caret at the end, or take all of it, so that what is typed goes there. It says whether text can be typed. */
    enter(it: HTMLElement, all: boolean): boolean {
      it.focus();
      if (isField(it)) {
        if (it.readOnly || it.disabled) return false;
        const end = it.value.length;
        // Some kinds of field, such as one for a number, have no selection to set.
        try {
          it.setSelectionRange(all ? 0 : end, end);
        } catch {
          if (all) it.select();
        }
        return true;
      }
      if (!it.isContentEditable) return it.getRootNode() instanceof ShadowRoot || focused() === it;
      const range = document.createRange();
      range.selectNodeContents(it);
      if (!all) range.collapse(false);
      const now = getSelection();
      now?.removeAllRanges();
      now?.addRange(range);
      return true;
    },
    hasText: (it: HTMLElement) => (isField(it) ? it.value !== "" : !!it.textContent),
    /** Choose an option by its label or value. It says which there are when there is no such one. */
    choose(it: Element, option: string): { chosen: string } | { all: string[] } | null {
      if (!(it instanceof HTMLSelectElement) || it.disabled) return null;
      const all = [...it.options].filter((one) => !one.disabled);
      const one = all.find((one) => one.label.trim() === option.trim()) ?? all.find((one) => one.value === option);
      if (!one) return { all: all.map((it) => it.label.trim()).slice(0, 50) };
      if (it.multiple) one.selected = true;
      else it.value = one.value;
      if (!it.multiple) it.selectedIndex = one.index;
      it.dispatchEvent(new Event("input", { bubbles: true, composed: true }));
      it.dispatchEvent(new Event("change", { bubbles: true }));
      return { chosen: one.label.trim() };
    },
    isFileField: (it: Element) => it instanceof HTMLInputElement && it.type === "file",
    /** Whether a click at `other` reaches `it`: it is in it, around it as its label, or drawn by it. */
    isHit(it: Element, other: Element | null): boolean {
      for (let at: Node | null = other; at; at = at.parentNode ?? (at as ShadowRoot).host ?? null) {
        if (at === it) return true;
        if (at instanceof HTMLLabelElement && at.control === it) return true;
      }
      return false;
    },
    describe: (it: Element) => {
      const name = it.id ? `#${it.id}` : it.classList[0] ? `.${it.classList[0]}` : "";
      return `<${it.tagName.toLowerCase()}${name.slice(0, 40)}>`;
    },
  };
}

export type Inside = ReturnType<typeof inside>;
export const WORLD = "servo";
export const INSIDE = `globalThis.servo ??= (${inside.toString()})();`;
