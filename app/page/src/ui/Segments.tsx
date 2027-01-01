import { type CSSProperties, type ReactNode, useLayoutEffect, useRef } from "react";

/** A few buttons of which one is on. What lies behind that one slides to the next, but is simply there at first. */
export function Segments({ label, className = "segs", style, children }: {
  label: string; className?: string; style?: CSSProperties; children: ReactNode;
}) {
  const own = useRef<HTMLDivElement>(null);
  const thumb = useRef<HTMLElement>(null);
  const last = useRef<Element | null>(null);
  const put = useRef(() => {
    const it = own.current!.querySelector<HTMLElement>(".sg.on");
    const { style, dataset } = thumb.current!;
    // Only another choice slides. A size that changed, such as the panel's, is followed at once.
    if (it && last.current && last.current !== it) dataset.slides = "";
    else if (it !== last.current || !it) delete dataset.slides;
    last.current = it;
    style.opacity = it ? "" : "0";
    if (!it) return;
    style.width = `${it.offsetWidth}px`;
    style.transform = `translateX(${it.offsetLeft}px)`;
  });
  const sizes = useRef<ResizeObserver | null>(null);
  useLayoutEffect(() => {
    const eye = (sizes.current = new ResizeObserver(() => put.current()));
    eye.observe(own.current!);
    return () => eye.disconnect();
  }, []);
  useLayoutEffect(() => {
    put.current();
    // Tabs come and go. One that is observed already stays so.
    for (const it of own.current!.querySelectorAll(".sg")) sizes.current!.observe(it);
  });
  return (
    <div ref={own} className={`well ${className}`} role="group" aria-label={label} style={style}>
      <i ref={thumb} className="sgt" aria-hidden onTransitionEnd={() => delete thumb.current!.dataset.slides} />
      {children}
    </div>
  );
}
