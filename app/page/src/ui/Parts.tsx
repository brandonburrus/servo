import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";

/** Something that opens and closes by growing. It keeps what it showed until it is closed. */
export function Grow({ show, className = "", children }: { show: boolean; className?: string; children: ReactNode }) {
  const own = useRef<HTMLDivElement>(null);
  const last = useRef(children);
  if (show) last.current = children;
  const [isOn, setOn] = useState(false);
  useLayoutEffect(() => {
    // It starts from closed, so that it grows when it is new too.
    if (show) void own.current?.offsetHeight;
    setOn(show);
  }, [show]);
  return (
    <div ref={own} className={`grow ${className} ${isOn ? "on" : ""}`} inert={!show}>
      <div>{last.current}</div>
    </div>
  );
}

/** What is too high for `most` scrolls there, and fades out where there is more. */
export function Pane({ most, isCommand = false, followsEnd = false, label, children }: {
  most: number; isCommand?: boolean; followsEnd?: boolean; label?: string; children: ReactNode;
}) {
  const own = useRef<HTMLDivElement>(null);
  const knob = useRef<HTMLElement>(null);
  const isAtEnd = useRef(true);
  const lastTop = useRef(0);
  const see = (isTurned = false) => {
    const it = own.current!;
    // Whoever scrolls it up leaves the end, and it is not taken back there.
    if (isTurned && it.scrollTop < lastTop.current - 1) isAtEnd.current = false;
    const length = isCommand ? 44 : 28;
    // Not for a line or two.
    const isTall = it.firstElementChild!.scrollHeight > most + (isCommand ? 0 : 40);
    it.style.maxHeight = isTall ? `${most}px` : "none";
    if (followsEnd && isAtEnd.current && isTall) it.scrollTop = it.scrollHeight;
    lastTop.current = it.scrollTop;
    const isMore = isTall && it.scrollTop + it.clientHeight < it.scrollHeight - 4;
    isAtEnd.current = !isMore;
    it.style.setProperty("--fu", `${(!isCommand || followsEnd) && it.scrollTop > 1 ? length : 0}px`);
    it.style.setProperty("--fd", `${isMore ? length : 0}px`);
    it.parentElement!.toggleAttribute("data-more", isMore);
    if (!knob.current) return;
    const height = it.clientHeight;
    const long = Math.max(24, (height * height) / it.scrollHeight);
    knob.current.style.cssText = isTall
      ? `height:${long}px;top:${((height - long) * it.scrollTop) / Math.max(1, it.scrollHeight - height)}px`
      : "display:none";
  };
  const latest = useRef(see);
  latest.current = see;
  useLayoutEffect(() => {
    const it = own.current!;
    const now = () => latest.current();
    const turned = () => latest.current(true);
    const eye = new ResizeObserver(now);
    eye.observe(it);
    eye.observe(it.firstElementChild!);
    it.addEventListener("scroll", turned, { passive: true });
    now();
    return () => {
      eye.disconnect();
      it.removeEventListener("scroll", turned);
    };
  }, []);
  return (
    <>
      <div
        ref={own} className={isCommand ? "scroll" : "thk scroll"} data-pane={most} tabIndex={isCommand ? 0 : undefined}
        role={label ? "group" : undefined} aria-label={label} {...(isCommand ? { "data-fade": "end" } : {})}
      >
        {children}
      </div>
      {!isCommand && <i ref={knob} className="kn4" />}
    </>
  );
}

/** What opens for as long as the search in the conversation is at a place in it. It has `data-seek`. */
export function useSought(own: React.RefObject<Element | null>, set: (isSought: boolean) => void) {
  useEffect(() => {
    const it = own.current;
    const seek = (event: Event) => set((event as CustomEvent<boolean>).detail);
    it?.addEventListener("sought", seek);
    return () => it?.removeEventListener("sought", seek);
  }, []);
}

/** Copy, with a check for a moment. The root lights up what was copied, by the button's name. */
export function useCopy(text: () => string): [isDone: boolean, copy: () => void] {
  const [isDone, setDone] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  return [
    isDone,
    () => {
      void navigator.clipboard.writeText(text());
      setDone(true);
      clearTimeout(timer.current);
      timer.current = setTimeout(() => setDone(false), 1200);
    },
  ];
}

/** Light up what a copy button took. */
export function flash(event: React.MouseEvent<HTMLElement>) {
  const button = (event.target as Element).closest('button[aria-label^="Copy the"]');
  if (!button) return;
  const root = event.currentTarget;
  let taken: (Element | null | undefined)[] = [];
  let out = 0;
  let radius = 10;
  if (button.closest(".cb")) {
    taken = [button.closest(".cb")];
    radius = 12;
  } else if (button.closest(".mew")) {
    taken = [button.closest(".mew")!.querySelector(".me")];
    radius = 19;
  } else {
    out = 6;
    const above = (it: Element | null | undefined) => it?.previousElementSibling;
    for (let it = above(button.closest(".fin")); it?.matches(".md"); it = above(it)) taken.push(it);
  }
  const boxes = taken.flatMap((it) => it?.getBoundingClientRect() ?? []);
  if (!boxes.length) return;
  const at = root.getBoundingClientRect();
  const left = Math.min(...boxes.map((it) => it.left)) - out;
  const top = Math.min(...boxes.map((it) => it.top)) - out;
  const light = document.createElement("div");
  light.setAttribute("aria-hidden", "true");
  Object.assign(light.style, {
    position: "absolute", zIndex: "1", pointerEvents: "none", background: "var(--accent)", opacity: "0",
    borderRadius: `${radius}px`, left: `${left - at.left}px`, top: `${top - at.top}px`,
    width: `${Math.max(...boxes.map((it) => it.right)) + out - left}px`,
    height: `${Math.max(...boxes.map((it) => it.bottom)) + out - top}px`,
  });
  root.append(light);
  light.animate([{ opacity: 0.38 }, { opacity: 0 }], { duration: 500, easing: "ease-in" })
    .onfinish = () => light.remove();
}
