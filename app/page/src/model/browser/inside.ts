import type { Box, Pin, Thing } from "./marks";

/**
 * What runs in a page, in a world of its own: it sees the page's elements, and the page's scripts see
 * nothing of it. It is sent as text, so it uses nothing from outside.
 */
function inside() {
  const SECRET = /(^|\s)(current-password|new-password|one-time-code|cc-(number|csc|exp|exp-month|exp-year))(\s|$)/i;
  /** Fields that were for a password once stay so when a button shows what is in them. */
  const were = new WeakSet<Element>();
  let changedAt = performance.now();
  let picture: HTMLImageElement | null = null;
  /** Something was typed or chosen and not sent, which is lost with the page. */
  let hasInput = false;
  addEventListener("input", (it) => (hasInput ||= it.isTrusted), true);
  addEventListener("submit", () => (hasInput = false), true);
  /** What Servo itself put on the page. The page did not change by that. */
  const ours = new WeakSet<Node>();
  const isOurs = ({ addedNodes, removedNodes, target }: MutationRecord) =>
    ours.has(target) || (addedNodes.length + removedNodes.length > 0 && [...addedNodes, ...removedNodes].every((it) => ours.has(it)));
  const watch = new MutationObserver((all) => {
    if (!all.every(isOurs)) changedAt = performance.now();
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
  const flat = (text: string | null | undefined) => (text ?? "").replace(/\s+/g, " ").trim();
  const above = (it: Element): Element | null => it.parentElement ?? (it.getRootNode() as ShadowRoot).host ?? null;
  const boxOf = (it: Element): Box => {
    const { left, top, width, height } = it.getBoundingClientRect();
    return { x: left + scrollX, y: top + scrollY, width, height };
  };

  // What the owner points at

  const KINDS: [selector: string, what: string][] = [
    ["button,[role=button],input[type=submit],input[type=button],input[type=reset],summary", "Button"], ["a[href],[role=link]", "Link"],
    ["h1,h2,h3,h4,h5,h6,[role=heading]", "Heading"], ["input,select,textarea,[role=textbox],[role=combobox],[contenteditable='']", "Field"],
    ["img,picture,svg,video,canvas,[role=img]", "Image"], ["th,[role=columnheader]", "Column"], ["tr,[role=row]", "Row"], ["td,[role=cell]", "Cell"],
    ["table,[role=table],[role=grid]", "Table"], ["li,[role=listitem]", "Item"], ["ul,ol,dl,[role=list]", "List"], ["nav,[role=navigation],[role=menu]", "Menu"],
    ["form", "Form"], ["label", "Label"], ["iframe", "Frame"], ["p", "Text"],
  ];
  const kindOf = (it: Element) => KINDS.find(([selector]) => it.matches(selector))?.[1] ?? (it.childElementCount || !it.textContent?.trim() ? "Part" : "Text");
  const textOf = (it: Element) => flat(isField(it) || it instanceof HTMLSelectElement ? "" : it instanceof HTMLElement ? it.innerText : it.textContent);
  const nameOf = (it: Element): string => {
    const by = it.getAttribute("aria-labelledby");
    const told = by && (it.getRootNode() as Document).getElementById?.(by.split(" ")[0]!)?.textContent;
    const labels = (it as HTMLInputElement).labels;
    const button = it instanceof HTMLInputElement && /^(submit|button|reset)$/.test(it.type) ? it.value : "";
    const own = [it.getAttribute("aria-label"), told, labels?.[0] && textOf(labels[0]), button, it.getAttribute("alt"), it.getAttribute("placeholder")];
    const [name] = own.map(flat).filter(Boolean);
    if (name) return name.slice(0, 60);
    // What is large is called by what it begins with.
    const line = it instanceof HTMLElement && !isField(it) && !(it instanceof HTMLSelectElement) ? it.innerText?.split("\n").map(flat).find(Boolean) : "";
    return (flat(line) || flat(it.getAttribute("title")) || kindOf(it)).slice(0, 60);
  };
  const found = new Map<number, WeakRef<Element>>();
  const ids = new WeakMap<Element, number>();
  // Another page, or this one loaded again, has none of these numbers.
  let last = Math.floor(Math.random() * 1e9) * 1000;
  const idOf = (it: Element) => {
    const known = ids.get(it);
    if (known) return known;
    last += 1;
    ids.set(it, last);
    found.set(last, new WeakRef(it));
    return last;
  };
  const DEEPER = " >>> ";
  /** What finds it again, also after the page was loaded anew. */
  const selectorOf = (it: Element): string => {
    const root = it.getRootNode() as Document | ShadowRoot;
    const only = (selector: string) => {
      const all = root.querySelectorAll(selector);
      return all.length === 1;
    };
    const steps: string[] = [];
    for (let at: Element | null = it; at; at = at.parentElement) {
      const test = at.getAttribute("data-testid");
      const own = [at.id && `#${CSS.escape(at.id)}`, test && `[data-testid="${CSS.escape(test)}"]`].find((it) => it && only(it));
      if (own) {
        steps.unshift(own);
        break;
      }
      const same = [...(at.parentElement?.children ?? [])].filter((one) => one.localName === at!.localName);
      steps.unshift(CSS.escape(at.localName) + (same.length > 1 ? `:nth-of-type(${same.indexOf(at) + 1})` : ""));
    }
    const path = steps.join(" > ");
    return "host" in root ? selectorOf(root.host) + DEEPER + path : path;
  };
  const again = (selector: string): Element | null => {
    let at: Document | ShadowRoot | null = document;
    let it: Element | null = null;
    try {
      for (const step of selector.split(DEEPER)) {
        it = at?.querySelector(step) ?? null;
        at = it?.shadowRoot ?? null;
      }
    } catch {
      return null;
    }
    return it;
  };
  const htmlOf = (it: Element): string => {
    // In a document of its own nothing of the copy loads or runs.
    const copies = document.implementation.createHTMLDocument("");
    const isLarge = it.getElementsByTagName("*").length > 400;
    const copy = copies.importNode(it, !isLarge);
    const own = [it, ...(isLarge ? [] : it.querySelectorAll("*"))];
    [copy, ...copy.querySelectorAll("*")].forEach((one, at) => {
      const from = own[at]!;
      if (isSecret(from) || (from as HTMLInputElement).type === "hidden") one.removeAttribute("value");
      for (const { name, value } of [...one.attributes]) if (value.length > 200) one.setAttribute(name, `${value.slice(0, 200)}…`);
    });
    for (const one of copy.querySelectorAll("script,style")) one.textContent = "";
    return copy.outerHTML.slice(0, 2000);
  };
  const thingOf = (it: Element): Thing => ({
    id: idOf(it), what: kindOf(it), name: nameOf(it), selector: selectorOf(it), text: textOf(it).slice(0, 500), html: htmlOf(it), box: boxOf(it),
  });
  const isSeen = (it: Element) => {
    const { width, height } = it.getBoundingClientRect();
    return width > 1 && height > 1 && getComputedStyle(it).visibility !== "hidden" && !it.closest("[aria-hidden=true]");
  };
  const secretFields = (root: Document | ShadowRoot): Element[] => [
    ...[...root.querySelectorAll("input,textarea")].filter(isSecret),
    ...[...root.querySelectorAll("*")].flatMap((it) => (it.shadowRoot ? secretFields(it.shadowRoot) : [])),
  ];

  // The pins, which the page's own scripts can't look into

  const INK = "#0c8478";
  let host: HTMLElement | null = null;
  const roots = new WeakMap<HTMLElement, ShadowRoot>();
  let pinned: { pin: Pin; parts: HTMLElement[] }[] = [];
  const NS = "http://www.w3.org/2000/svg";
  const styled = <T extends HTMLElement | SVGElement>(it: T, style: Record<string, string>): T => {
    for (const [name, value] of Object.entries(style)) it.style.setProperty(name, value);
    return it;
  };
  const placed = () => {
    for (const { pin, parts } of pinned) {
      let it = pin.id ? found.get(pin.id)?.deref() : undefined;
      if (pin.selector && !it?.isConnected) it = again(pin.selector) ?? undefined;
      const isGone = !!pin.selector && !it;
      const { x, y, width, height } = it ? boxOf(it) : pin.box;
      const room = pin.kind === "element" ? 3 : 0;
      const [ring, dot] = parts as [HTMLElement, HTMLElement];
      for (const one of parts) one.style.setProperty("display", isGone || !width ? "none" : "flex");
      styled(ring, { left: `${x - room}px`, top: `${y - room}px`, width: `${width + 2 * room}px`, height: `${height + 2 * room}px` });
      styled(dot, { left: `${x + width + room - 12}px`, top: `${Math.max(y - room - 10, 2)}px` });
    }
  };
  /** Something of Servo's over the page, which takes no clicks and is not read. */
  const over = (position: string) => {
    const it = document.createElement("div");
    ours.add(it);
    it.setAttribute("aria-hidden", "true");
    return styled(it, { all: "initial", position, left: "0", top: "0", width: "0", height: "0", "z-index": "2147483647", "pointer-events": "none" });
  };
  let hit: HTMLElement | null = null;
  let isBare = false;
  const ticks = () => {
    if (!host) return;
    if (!host.isConnected) document.documentElement.append(host);
    placed();
    setTimeout(ticks, 300);
  };
  addEventListener("scroll", () => pinned.length && placed(), { capture: true, passive: true });
  addEventListener("resize", () => pinned.length && placed());

  const isField = (it: Element): it is HTMLInputElement | HTMLTextAreaElement => /^(INPUT|TEXTAREA)$/.test(it.tagName);
  return {
    isSecret,
    isFocusSecret: () => document.hasFocus() && isSecret(focused()),
    /** How long nothing changed, in milliseconds. */
    quiet: () => performance.now() - changedAt,
    hasInput: () => hasInput,
    isPlaying: () => [...document.querySelectorAll<HTMLMediaElement>("video,audio")].some((it) => !it.paused && !it.muted),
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
    /** Grows with each change, so that what was looked at can be told from what there is now. */
    /** Where the icons of the site are, the best for a small place first. */
    icons(): string[] {
      const size = (it: HTMLLinkElement) => {
        if (it.type === "image/svg+xml" || it.sizes.contains("any")) return 32;
        return parseInt(it.sizes[0] ?? "", 10) || 16;
      };
      // Two points of the screen for each of the window's, and a large one rather than one that is too small.
      const far = (it: HTMLLinkElement) => (size(it) >= 28 ? size(it) - 28 : 1000 - size(it));
      const named = [...document.querySelectorAll<HTMLLinkElement>("link[rel~=icon i][href]")];
      return [...named.sort((a, b) => far(a) - far(b)).map((it) => it.href), new URL("/favicon.ico", location.href).href];
    },
    /** Load a picture, and keep it so that it can be read. */
    loads: (url: string) => new Promise<boolean>((done) => {
      picture = new Image();
      picture.onload = () => done(true);
      picture.onerror = () => done(false);
      picture.src = url;
    }),
    stamp: () => [Math.round(changedAt), scrollX, scrollY, innerWidth, innerHeight].join(),
    scrolled: (): [number, number] => [scrollX, scrollY],
    /** What the owner means by a point of the window. Of what a button holds it is the button. */
    thingAt(x: number, y: number): Thing | null {
      let it = document.elementFromPoint(x, y);
      while (it?.shadowRoot) {
        const next: Element | null = it.shadowRoot.elementFromPoint(x, y);
        if (!next || next === it) break;
        it = next;
      }
      if (!it || it === document.documentElement || it === document.body) return null;
      for (let at: Element | null = it; at; at = above(at)) if (/^(Button|Link|Field|Image|Heading)$/.test(kindOf(at))) return thingOf(at);
      return thingOf(it);
    },
    /** What on the page can be called something with `typed` in it, and otherwise what stands out. */
    things(typed: string, most: number): Thing[] {
      const low = typed.toLowerCase();
      const large = "h1,h2,h3,button,[role=button],input,select,textarea,th,table,nav,form,img[alt]";
      const all = [...document.querySelectorAll(low ? `${large},a[href],label,summary,li,td,p,span,i,em,strong,b,div,section` : large)];
      const names = new Set<string>();
      const things: Thing[] = [];
      for (const it of all.slice(0, 5000)) {
        if (things.length >= most) break;
        if (low && !it.matches(large) && it.childElementCount) continue;
        const name = nameOf(it);
        if (low && !name.toLowerCase().split(/[^\p{L}\p{N}]+/u).some((word) => word.startsWith(low)) && !name.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, "-").startsWith(low)) continue;
        if (names.has(name) || !isSeen(it)) continue;
        names.add(name);
        things.push(thingOf(it));
      }
      return things;
    },
    /** The names of what is in a part of the page, the outermost first. */
    within({ x, y, width, height }: Box): string[] {
      const names = new Set<string>();
      for (const it of [...document.querySelectorAll("h1,h2,h3,h4,button,a[href],input,select,textarea,th,td,img,p,li,label,section,article,text")].slice(0, 5000)) {
        const own = boxOf(it);
        const [right, down] = [own.x + own.width / 2, own.y + own.height / 2];
        if (right < x || right > x + width || down < y || down > y + height || !isSeen(it)) continue;
        names.add(`${kindOf(it)} ${JSON.stringify(nameOf(it))}`);
        if (names.size === 12) break;
      }
      return [...names];
    },
    /** What finds the smallest part of the page that holds all of a box. */
    around({ x, y, width, height }: Box): string | null {
      let it = document.elementFromPoint(x + width / 2 - scrollX, y + height / 2 - scrollY);
      const holds = (own: Box) => own.x <= x && own.y <= y && own.x + own.width >= x + width && own.y + own.height >= y + height;
      while (it && it !== document.body && !holds(boxOf(it))) it = it.parentElement;
      return it && it !== document.body && it !== document.documentElement ? selectorOf(it) : null;
    },
    /** Scroll what is at a point, or what is around it when that is at its end. */
    rolls(x: number, y: number, deltaX: number, deltaY: number) {
      for (let it = document.elementFromPoint(x, y); it; it = above(it)) {
        if (it === document.body || it === document.documentElement) break;
        const { overflowX, overflowY } = getComputedStyle(it);
        const { scrollLeft, scrollTop } = it;
        it.scrollBy({ left: /auto|scroll/.test(overflowX) ? deltaX : 0, top: /auto|scroll/.test(overflowY) ? deltaY : 0, behavior: "instant" });
        if (it.scrollLeft !== scrollLeft || it.scrollTop !== scrollTop) return;
      }
      scrollBy({ left: deltaX, top: deltaY, behavior: "instant" });
    },
    /** Where the fields are that only the owner may see. */
    secrets: () => secretFields(document).map(boxOf),
    /** Show `pins` in place of the ones before. */
    pins(pins: Pin[]) {
      pinned = [];
      if (!pins.length) {
        host?.remove();
        host = null;
        return;
      }
      const isNew = !host;
      host ??= over("absolute");
      roots.set(host, roots.get(host) ?? host.attachShadow({ mode: "closed" }));
      const root = roots.get(host)!;
      root.replaceChildren();
      for (const pin of pins) {
        const ink = pin.isDone ? "#3f8f1f" : INK;
        const ring = styled(document.createElement("div"), { position: "absolute", "box-sizing": "border-box", "border-radius": "7px" });
        if (!pin.isDone && pin.kind === "element") styled(ring, { "box-shadow": "0 0 0 1.5px rgba(12,132,120,.6)" });
        if (!pin.isDone && pin.kind === "area") styled(ring, { border: `1.5px dashed ${INK}`, background: "rgba(12,132,120,.07)" });
        if (!pin.isDone && pin.path) {
          const svg = styled(document.createElementNS(NS, "svg"), { position: "absolute", left: "0", top: "0", width: "1px", height: "1px", overflow: "visible" });
          const line = styled(document.createElementNS(NS, "path"), { fill: "none", stroke: INK, "stroke-width": "3px", "stroke-linecap": "round", "stroke-linejoin": "round" });
          line.setAttribute("d", pin.path);
          svg.append(line);
          root.append(svg);
        }
        const dot = styled(document.createElement("div"), {
          position: "absolute", width: "22px", height: "22px", "border-radius": "11px", background: ink, color: "#fff", "align-items": "center", "justify-content": "center",
          font: "650 12px/22px system-ui,sans-serif", "box-shadow": "0 0 0 2px #fff,0 2px 6px rgba(0,0,0,.25)",
        });
        dot.textContent = pin.isDone ? "✓" : String(pin.n);
        root.append(ring, dot);
        pinned.push({ pin, parts: [ring, dot] });
      }
      if (isNew) ticks();
      else placed();
    },
    /** Where the numbers of the pins are. */
    dots: () => pinned.flatMap(({ pin, parts }) => (parts[1]!.style.display === "none" ? [] : { tag: pin.tag, box: boxOf(parts[1]!) })),
    /** Hide the pins, and the mark of a click, for a picture that is not to have them. */
    pinsShown(isShown: boolean) {
      isBare = !isShown;
      for (const it of [host, hit]) it?.style.setProperty("visibility", isShown ? "visible" : "hidden");
    },
    /** Show the owner where Servo clicks, for a moment. */
    clicks(x: number, y: number) {
      hit?.remove();
      const mine = over("fixed");
      hit = mine;
      if (isBare) mine.style.setProperty("visibility", "hidden");
      const ring = styled(document.createElement("div"), {
        position: "absolute", left: `${x - 18}px`, top: `${y - 18}px`, width: "36px", height: "36px", "box-sizing": "border-box", "border-radius": "50%",
        border: "3px solid #12a594", background: "rgba(18,165,148,.16)",
        "box-shadow": "0 0 0 2px #fff,0 0 0 3px rgba(0,0,0,.4),0 3px 12px rgba(0,0,0,.3),inset 0 0 0 1px rgba(255,255,255,.7)",
      });
      mine.attachShadow({ mode: "closed" }).append(ring);
      document.documentElement.append(mine);
      const easing = "cubic-bezier(.2,.8,.2,1)";
      if (!matchMedia("(prefers-reduced-motion:reduce)").matches) {
        ring.animate([{ opacity: 0, transform: "scale(1.7)" }, { opacity: 1, transform: "none" }], { duration: 160, easing });
        ring.animate([{ opacity: 1 }, { opacity: 0 }], { delay: 1060, duration: 400, easing, fill: "forwards" });
      }
      setTimeout(() => {
        mine.remove();
        if (hit === mine) hit = null;
      }, 1460);
    },
    describe: (it: Element) => {
      const name = it.id ? `#${it.id}` : it.classList[0] ? `.${it.classList[0]}` : "";
      return `<${it.tagName.toLowerCase()}${name.slice(0, 40)}>`;
    },
  };
}

export type Inside = ReturnType<typeof inside>;
export const WORLD = "servo";
/** The same for a canvas, whose page is in the same world. */
export const MODULE = `export default (${inside.toString()})();`;
export const INSIDE = `globalThis.servo ??= (${inside.toString()})();`;
