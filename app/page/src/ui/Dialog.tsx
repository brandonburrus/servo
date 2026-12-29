import { type ReactNode, useEffect, useRef } from "react";
import { Icon } from "./icons";

/** A dialog in the middle of the window. Escape, the button, and a click beside it close it. */
export function Dialog({ title, width, back, close, tools, children }: {
  title: string; width: number; close: () => void; tools?: ReactNode; children: ReactNode;
  /** Goes one step back, which Escape does first. */
  back?: (() => void) | undefined;
}) {
  const own = useRef<HTMLDialogElement>(null);
  useEffect(() => own.current?.showModal(), []);
  return (
    <dialog
      ref={own} className="setw sheet" aria-label={title} style={{ "--w": `${width}px` } as React.CSSProperties}
      onCancel={(event) => {
        event.preventDefault();
        (back ?? close)();
      }}
      onMouseDown={(event) => {
        if (event.target !== own.current) return;
        const it = own.current.getBoundingClientRect();
        const isInside = event.clientX >= it.left && event.clientX <= it.right && event.clientY >= it.top && event.clientY <= it.bottom;
        if (!isInside) close();
      }}
    >
      <header>
        {back && <button type="button" className="ib sback" aria-label="Back" title="Back  esc" onClick={back}><Icon of="BACK" /></button>}
        <h2 className="cut">{title}</h2>
        {tools}
        <button type="button" className="ib" aria-label="Close" onClick={close} style={{ marginRight: -8 }}><Icon of="X" /></button>
      </header>
      {children}
    </dialog>
  );
}
