import { type ReactNode, useEffect, useRef } from "react";
import { Icon } from "./icons";

/** A dialog in the middle of the window. Escape, the button, and a click beside it close it. */
export function Dialog({ title, width, back, close, tools, className = "", children }: {
  title: string; width: number; close: () => void; tools?: ReactNode; className?: string; children: ReactNode;
  /** Goes one step back, which Escape does first. */
  back?: (() => void) | undefined;
}) {
  const own = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const it = own.current!;
    it.showModal();
    // The browser would take the first button there is.
    (it.querySelector<HTMLElement>("[data-first]") ?? it).focus({ preventScroll: true });
  }, []);
  // Servo says more of a page after a dot.
  const [name, ...rest] = title.split(" · ");
  return (
    <dialog
      ref={own} tabIndex={-1} className={`setw sheet ${className}`} aria-label={title} style={{ "--w": `${width}px` } as React.CSSProperties}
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
        <h2 className="cut">{name}{rest.length > 0 && <span className="sm2">{rest.join(", ")}</span>}</h2>
        {tools}
        <button type="button" className="ib" aria-label="Close" onClick={close} style={{ marginRight: -8 }}><Icon of="X" /></button>
      </header>
      {children}
    </dialog>
  );
}

/** One line of what a dialog is about. */
export const Fact = ({ name, help, value }: { name: string; help: ReactNode; value: ReactNode }) => (
  <div className="srow">
    <span style={{ flex: 1, minWidth: 0 }}><span className="gl1">{name}</span>{help && <span className="gl2 lines3">{help}</span>}</span>
    <span className="num" style={{ color: "var(--ink)" }}>{value}</span>
  </div>
);
