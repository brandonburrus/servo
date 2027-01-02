import { useEffect, useState } from "react";
import type { Host, OwnWindow, Press } from "../model/host";

const NAMES: Record<Press, string> = { minimize: "Minimize", maximize: "Maximize", close: "Close" };
const SHAPES: Record<Press | "restore", string> = {
  minimize: "M4 10.5h8", maximize: "M4.5 4.5h7v7h-7z", restore: "M4 6.5h5.5V12H4zM6.5 6.5V4H12v5.5H9.5", close: "m4.5 4.5 7 7m0-7-7 7",
};

/** The window's own buttons, at the ends where the desktop has them. What else is up there leaves them room, by `--ends`. */
export function WindowButtons({ host }: { host: Host }) {
  return host.window ? <Buttons own={host.window} /> : null;
}

function Buttons({ own }: { own: OwnWindow }) {
  const [isLarge, setLarge] = useState(false);
  useEffect(() => own.grows(setLarge), [own]);
  return (["left", "right"] as const).map((side) => !!own[side].length && (
    <div key={side} className={`wbs ${side}`} role="group" aria-label="Window">
      {own[side].map((it) => {
        const isBack = it === "maximize" && isLarge;
        return (
          // It takes no keyboard focus from the message field.
          <button key={it} type="button" tabIndex={-1} aria-label={isBack ? "Restore" : NAMES[it]} onMouseDown={(event) => event.preventDefault()} onClick={() => own.press(it)}>
            <svg viewBox="0 0 16 16" aria-hidden fill="none" stroke="currentColor" strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round"><path d={SHAPES[isBack ? "restore" : it]} /></svg>
          </button>
        );
      })}
    </div>
  ));
}
