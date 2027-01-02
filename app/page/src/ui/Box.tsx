import { type ReactNode, type RefObject, createContext, useContext, useRef, useState } from "react";
import { LINES_MOST, isLong } from "../model/spoken";
import { Icon, Ui } from "./icons";
import { useCopy, useSought } from "./Parts";
import { Unended } from "./Rich";

/** Whether something long shows all of its rows, as a file does and a block in a conversation doesn't. */
export const Entire = createContext(false);

/** The first rows of something long, and the button for the others. `count` is how many show when it is open. */
export function useCut(count: number, own: RefObject<Element | null>, { what = "line", isAll = false } = {}) {
  const isOpen = useContext(Unended);
  const [isWhole, setWhole] = useState(isAll);
  const [isSought, setSought] = useState(false);
  useSought(own, setSought);
  const canCut = isLong(count, isOpen) && !useContext(Entire);
  const isCut = canCut && !isWhole && !isSought;
  const more = count - LINES_MOST;
  return {
    isCut, isSought,
    /** Show all rows. */
    opens: () => setWhole(true),
    /** Whether the row `at` waits for the button. */
    isOut: (at: number) => isCut && at >= LINES_MOST,
    button: canCut && (
      <button type="button" className="cbm" aria-expanded={!isCut} onClick={() => (setWhole(isCut), setSought(false))}>
        <Ui of={isCut ? "chevron-down" : "chevron-up"} size={14} />{!isCut ? "Show less" : `Show ${more.toLocaleString()} more ${what}${more === 1 ? "" : "s"}`}
      </button>
    ),
  };
}

export function CopyButton({ text, name }: { text: () => string; name: string }) {
  const [isDone, copy] = useCopy(text);
  return <button type="button" className={`ib sm ${isDone ? "on" : ""}`} aria-label={name} title={name} onClick={copy}><Icon of={isDone ? "CHECK" : "COPY"} /></button>;
}

/** A block with its name on its edge, and its buttons under the pointer. */
export function Box({ title, copies, name = "Copy the code", buttons, foot, isCut = false, className = "", own, children }: {
  title: ReactNode; copies: () => string; name?: string; buttons?: ReactNode; foot?: ReactNode; isCut?: boolean; className?: string;
  own?: RefObject<HTMLFieldSetElement | null>; children: ReactNode;
}) {
  const other = useRef<HTMLFieldSetElement>(null);
  return (
    <fieldset className={`cb ${isCut ? "cut1" : ""} ${className}`} ref={own ?? other} data-seek={own ? true : undefined}>
      {title && <legend>{title}</legend>}
      <div className="cbb"><span className="cbs">{buttons}<CopyButton text={copies} name={name} /></span>{children}</div>
      {foot}
    </fieldset>
  );
}

/** Two buttons for what opens and closes in a block. */
export function AllButtons({ isAllOpen, isAllShut, turn }: { isAllOpen: boolean; isAllShut: boolean; turn: (isOpen: boolean) => void }) {
  return (
    <>
      <button type="button" className="ib sm" aria-label="Expand all" title="Expand all" disabled={isAllOpen} onClick={() => turn(true)}><Ui of="chevrons-up-down" size={16} /></button>
      <button type="button" className="ib sm" aria-label="Collapse all" title="Collapse all" disabled={isAllShut} onClick={() => turn(false)}><Ui of="chevrons-down-up" size={16} /></button>
    </>
  );
}
