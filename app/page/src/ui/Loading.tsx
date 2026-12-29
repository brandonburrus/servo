import { useEffect, useRef } from "react";
import { DOTS, FRONT, SIDE, facesAt } from "../model/mark";

const SIZE = 384;

/** Servo's mark in dots, which sways and turns, as the terminal draws it. */
export function Loading() {
  const own = useRef<HTMLCanvasElement>(null);
  useEffect(() => {
    const it = own.current!;
    const pen = it.getContext("2d")!;
    const isStill = matchMedia("(prefers-reduced-motion:reduce)").matches;
    const step = (SIZE * 2) / DOTS;
    const ends = ["--a", "--b"].map((name) => {
      // The build shortens colors, and the canvas gives each one back with six digits.
      pen.fillStyle = getComputedStyle(it).getPropertyValue(name);
      const hex = String(pen.fillStyle).slice(1);
      return [0, 2, 4].map((at) => parseInt(hex.slice(at, at + 2), 16));
    }) as [number[], number[]];
    const colors = Array.from({ length: 2 * DOTS - 1 }, (_, n) =>
      ends[0].map((from, at) => Math.round(from + ((ends[1][at]! - from) * n) / (2 * DOTS - 2))).join(","),
    );
    const faces = new Uint8Array(DOTS * DOTS);
    let frame = 0;
    let began = 0;
    let last = -Infinity;
    const draw = (now: number) => {
      began ||= now;
      if (now - last > 30) {
        last = now;
        facesAt(isStill ? 0 : (now - began) / 1000, faces);
        pen.clearRect(0, 0, it.width, it.height);
        for (let n = 0; n < faces.length; n += 1) {
          const face = faces[n];
          if (face !== FRONT && face !== SIDE) continue;
          const x = n % DOTS;
          const y = (n - x) / DOTS;
          pen.fillStyle = `rgba(${colors[x + y]},${face === SIDE ? 0.5 : 1})`;
          pen.beginPath();
          pen.arc((x + 0.5) * step, (y + 0.5) * step, step * 0.3, 0, 7);
          pen.fill();
        }
      }
      if (!isStill) frame = requestAnimationFrame(draw);
    };
    frame = requestAnimationFrame(draw);
    return () => cancelAnimationFrame(frame);
  }, []);
  return (
    <div className="page load" role="status" data-tauri-drag-region style={{ gap: 20 }}>
      <canvas ref={own} width={SIZE * 2} height={SIZE * 2} aria-hidden style={{ width: SIZE, height: SIZE, maxWidth: "80vmin", maxHeight: "80vmin" }} />
      <span className="loadt" style={{ fontSize: 14, lineHeight: "20px", color: "var(--dim)" }}>Loading</span>
    </div>
  );
}
