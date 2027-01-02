import { useEffect, useRef } from "react";
import { Awaited } from "./Coming";
import { Icon, Line } from "./icons";
import { keyed } from "../model/system";

const ABOVE = "M8 13V3M3.6 7.4 8 3l4.4 4.4";
const BELOW = "M8 3v10M3.6 8.6 8 13l4.4-4.400";

/** The field that finds text, with how many places it found and the way to the next one. */
export function FindBar({ text, count, place, isReading, isCut = false, calls, name, enter, look, go, close, stays = false }: {
  text: string; count: number; place: number; isReading: boolean; isCut?: boolean;
  /** Changes when it should get the keyboard, which it does not have at 0. */
  calls: number; name: string;
  /** Where Return goes. */
  enter: "above" | "below";
  look: (text: string) => void; go: (to: "above" | "below") => void; close: () => void;
  /** Whether it stays when it is empty, so that there is nothing to close. */
  stays?: boolean;
}) {
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (!calls) return;
    field.current!.focus({ preventScroll: true });
    field.current!.select();
  }, [calls]);
  const said =
    !text.trim() ? "" : count ? `${place ? `${place.toLocaleString("en-US")} of ` : ""}${count.toLocaleString("en-US")}`
    : isReading ? "" : "Not found";
  const other = enter === "above" ? "below" : "above";
  const step = (to: "above" | "below", key: string) => {
    const label = to === "above" ? "The one above" : "The one below";
    return (
      <button type="button" className="ib xs" aria-label={label} title={keyed(`${label}  ${key}`)} disabled={!count} onMouseDown={(event) => event.preventDefault()} onClick={() => go(to)}>
        <Line d={to === "above" ? ABOVE : BELOW} size={14} />
      </button>
    );
  };
  return (
    <div role="search" className="findb">
      <span style={{ display: "flex", color: "var(--dim)" }}><Icon of="FIND" /></span>
      <input
        ref={field} type="text" data-find aria-label={name} placeholder={name} value={text} spellCheck={false} autoComplete="off"
        onChange={(event) => look(event.target.value)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Escape") close();
          else if (event.key === "Enter") go(event.shiftKey ? other : enter);
          else return;
          event.preventDefault();
          event.stopPropagation();
        }}
      />
      <span className="fcount" role="status">
        {said}{isReading && !!text.trim() && <span title="Still reading older messages"><Awaited>…</Awaited></span>}
        {isCut && !isReading && !!text.trim() && <span title="Some older messages could not be read">+</span>}
      </span>
      {step("above", enter === "above" ? "↩" : "⇧↩")}
      {step("below", enter === "below" ? "↩" : "⇧↩")}
      {(!stays || text) && <button type="button" className="ib xs" aria-label={stays ? "Clear the search" : "Close the search"} title={stays ? "Clear  esc" : "Close  esc"} onClick={close}><Icon of="X" /></button>}
    </div>
  );
}
