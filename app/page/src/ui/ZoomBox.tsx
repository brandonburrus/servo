import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Icon, Line } from "./icons";

const MINUS = "M3.200 8h9.600";

/** What stands under a file: what it is, and what changes how it is seen. */
export const Foot = ({ facts, children }: { facts: ReactNode[]; children?: ReactNode }) => (
  <div className="vwf"><span className="vwfs">{facts.map((it, n) => <span key={n}>{it}</span>)}</span>{children}</div>
);

export const STEPS = [0.1, 0.25, 0.5, 0.75, 1, 1.5, 2, 3, 4, 8, 16, 32];
export interface Zoom { scale: number; x: number; y: number; isFit: boolean; by: (to: number | null, at?: { x: number; y: number }) => void; step: (d: 1 | -1) => void; move: (x: number, y: number) => void; box: (it: HTMLDivElement | null) => void }
export function useZoom(width: number, height: number): Zoom {
  const [it, box] = useState<HTMLDivElement | null>(null);
  const [room, setRoom] = useState({ w: 400, h: 400 });
  const [own, set] = useState<{ s: number | null; x: number; y: number }>({ s: null, x: 0, y: 0 });
  useLayoutEffect(() => {
    if (!it) return;
    const eye = new ResizeObserver(() => it.clientWidth && setRoom({ w: it.clientWidth, h: it.clientHeight }));
    eye.observe(it);
    return () => eye.disconnect();
  }, [it]);
  const fit = Math.min(1, (room.w - 32) / width, (room.h - 32) / height);
  const keep = (s: number, x: number, y: number) => {
    const [mx, my] = [Math.max(0, (width * s - room.w) / 2 + 24), Math.max(0, (height * s - room.h) / 2 + 24)];
    return { x: Math.max(-mx, Math.min(mx, x)), y: Math.max(-my, Math.min(my, y)) };
  };
  const scale = own.s ?? fit;
  const by: Zoom["by"] = (to, at = { x: 0, y: 0 }) => set((was) => {
    if (to === null) return { s: null, x: 0, y: 0 };
    const from = was.s ?? fit;
    const s = Math.max(Math.min(fit, 0.1), Math.min(32, to));
    return { s, ...keep(s, at.x - ((at.x - was.x) * s) / from, at.y - ((at.y - was.y) * s) / from) };
  });
  return {
    scale, x: own.x, y: own.y, isFit: own.s === null, by, box,
    step: (d) => by(d > 0 ? STEPS.find((it) => it > scale * 1.01) ?? 32 : STEPS.findLast((it) => it < scale * 0.99) ?? 0.1),
    move: (x, y) => set((was) => ({ ...was, ...keep(was.s ?? fit, was.x + x, was.y + y) })),
  };
}
export const ZoomButtons = ({ scale, isFit, step, by, fits = "Fit in the panel" }: Pick<Zoom, "scale" | "isFit" | "step" | "by"> & { fits?: string }) => (
  <span className="vwz">
    <button type="button" className="ib sm" aria-label="Zoom out" title="Zoom out" onClick={() => step(-1)}><Line d={MINUS} /></button>
    <button type="button" className="tx vwp" title={isFit ? "Show its real size" : fits} onClick={() => by(isFit ? 1 : null)}>{Math.round(scale * 100)}%</button>
    <button type="button" className="ib sm" aria-label="Zoom in" title="Zoom in" onClick={() => step(1)}><Icon of="PLUS" /></button>
  </span>
);

export type Ground = "checks" | "light" | "dark";
/** Where a picture lies. It is dragged, and zoomed at the pointer. */
export function Stage({ zoom, width, height, ground = null, label, isMain = true, children }: { zoom: Zoom; width: number; height: number; ground?: Ground | null; label: string; isMain?: boolean; children: ReactNode }) {
  const mine = useRef<HTMLDivElement>(null);
  const now = useRef(zoom);
  now.current = zoom;
  const [isHeld, hold] = useState(false);
  const { box: measure } = zoom;
  useLayoutEffect(() => { if (isMain) measure(mine.current); }, [isMain, measure]);
  useEffect(() => {
    const it = mine.current!;
    const wheel = (event: WheelEvent) => {
      event.preventDefault();
      const z = now.current;
      const box = it.getBoundingClientRect();
      if (event.ctrlKey || event.metaKey) z.by(z.scale * Math.exp(-event.deltaY * 0.01), { x: event.clientX - box.left - box.width / 2, y: event.clientY - box.top - box.height / 2 });
      else z.move(-event.deltaX, -event.deltaY);
    };
    it.addEventListener("wheel", wheel, { passive: false });
    return () => it.removeEventListener("wheel", wheel);
  }, []);
  const at = (event: { clientX: number; clientY: number }) => {
    const box = mine.current!.getBoundingClientRect();
    return { x: event.clientX - box.left - box.width / 2, y: event.clientY - box.top - box.height / 2 };
  };
  return (
    <div
      ref={mine} className={`vws ${isHeld ? "held" : ""}`} tabIndex={0} role="group" aria-label={label}
      onPointerDown={(event) => { if (event.button) return; event.currentTarget.setPointerCapture(event.pointerId); hold(true); }}
      onPointerMove={(event) => isHeld && zoom.move(event.movementX, event.movementY)} onPointerUp={() => hold(false)} onPointerCancel={() => hold(false)}
      onDoubleClick={(event) => zoom.by(zoom.isFit ? Math.max(1, zoom.scale * 2) : null, at(event))}
      onKeyDown={(event) => {
        if (event.metaKey || event.ctrlKey) return;
        const to = { ArrowLeft: [40, 0], ArrowRight: [-40, 0], ArrowUp: [0, 40], ArrowDown: [0, -40] }[event.key];
        if (to) zoom.move(to[0]!, to[1]!);
        else if (event.key === "+" || event.key === "=") zoom.step(1);
        else if (event.key === "-") zoom.step(-1);
        else if (event.key === "0") zoom.by(null);
        else return;
        event.preventDefault();
      }}
    >
      <div className={`vwi ${ground ?? ""} ${zoom.scale >= 3 ? "px" : ""}`} style={{ width: width * zoom.scale, height: height * zoom.scale, transform: `translate(-50%,-50%) translate(${zoom.x}px,${zoom.y}px)` }}>{children}</div>
    </div>
  );
}

