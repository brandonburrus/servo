import { useLayoutEffect, useRef } from "react";
import type { Looks } from "../model/look";
import type { Settings } from "../model/settings";
import { SettingsWindow } from "./Settings";

/** The settings over the page of a browser. Escape, the button, and a click beside them close them. */
export function SettingsLayer({ close, ...rest }: { settings: Settings; looks: Looks; first: string; close: () => void }) {
  const own = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const it = own.current!;
    it.showModal();
    it.focus({ preventScroll: true });
    // Closed as a dialog, it gives the keyboard back to where it was.
    return () => it.close();
  }, []);
  return (
    <dialog
      ref={own} tabIndex={-1} className="oset" aria-label="Settings" onClose={close}
      onCancel={(event) => {
        // A dialog over this one, such as the one for a folder, closes by itself.
        if (event.target !== own.current) return;
        event.preventDefault();
        close();
      }}
      onMouseDown={(event) => event.target === own.current && close()}
    >
      <SettingsWindow {...rest} close={close} />
    </dialog>
  );
}
