import { hint } from "../model/keys";
import type { Place } from "../model/place";
import { useBelow } from "./below";
import { MenuItem, useMenuKeys } from "./RowMenu";

/** What the plus at the top starts. It opens below the button. */
export function NewMenu({ place, isOpen, close, button, side }: {
  place: Place; isOpen: boolean; close: () => void; button: () => Element | null; side: "left" | "right";
}) {
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  useBelow(isOpen, button, keys.ref, side);
  const act = (does: () => void) => () => { close(); does(); };
  return (
    <div
      {...keys} className={`glass pop ${side === "left" ? "tl2" : "tr"} ${isOpen ? "on" : ""}`} role="menu" aria-label="New" inert={!isOpen}
      style={{ position: "absolute", top: 0, left: 0, width: 206, boxSizing: "border-box", borderRadius: 16, padding: 6, outline: "none" }}
    >
      <MenuItem name="New Session" icon="message-square-plus" keys={hint("new")} pick={act(() => place.newHere())} />
      <div className="sepl" />
      <MenuItem name="New Project…" icon="folder-plus" keys={hint("project")} pick={act(() => place.projects(true))} />
      <MenuItem name="Open Folder…" icon="folder-open" keys={hint("folder")} pick={act(() => void place.chooseFolder())} />
    </div>
  );
}
