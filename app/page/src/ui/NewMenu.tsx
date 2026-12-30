import type { Place } from "../model/place";
import { MenuItem, useMenuKeys } from "./RowMenu";

/** What the plus at the top starts. It opens below the button. */
export function NewMenu({ place, isOpen, close, className, style }: {
  place: Place; isOpen: boolean; close: () => void; className: string; style: React.CSSProperties;
}) {
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  const act = (does: () => void) => () => { close(); does(); };
  return (
    <div
      {...keys} className={`glass pop ${className} ${isOpen ? "on" : ""}`} role="menu" aria-label="New" inert={!isOpen}
      style={{ position: "absolute", width: 206, boxSizing: "border-box", borderRadius: 16, padding: 6, outline: "none", ...style }}
    >
      <MenuItem name="New Session" icon="message-square-plus" keys="⌘N" pick={act(() => place.newHere())} />
      <div className="sepl" />
      <MenuItem name="New Project…" icon="folder-plus" keys="⇧⌘N" pick={act(() => place.projects(true))} />
      <MenuItem name="Open Folder…" icon="folder-open" keys="⌘O" pick={act(() => void place.chooseFolder())} />
    </div>
  );
}
