import { useRef, useState } from "react";
import type { Conversation, Part } from "../model/conversation";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { useBelow } from "./below";
import { iconOf } from "./Canvas";
import { Ui } from "./icons";
import { TabIcon } from "./TabIcon";
import { useMenuKeys } from "./RowMenu";

/** What can be opened beside the conversation: the parts of the panel that have no tab, the canvases that were closed, and what plugins have. */
export function TabMenu({ at, parts }: { at: Conversation; parts: Part[] }) {
  const { closed } = useStore(at.canvases);
  const [isOpen, setOpen] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  useBelow(isOpen, () => button.current, keys.ref, "left");
  if (!closed.length && !parts.length) return null;
  const close = () => setOpen(false);
  return (
    <>
      <button ref={button} type="button" className="ib" aria-label="Open a tab" title="Open a tab" aria-haspopup="menu" aria-expanded={isOpen} onClick={() => setOpen(!isOpen)} style={{ margin: "0 -4px" }}><Ui of="plus" size={15} /></button>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} />}
      <div
        {...keys} className={`glass pop tl2 ${isOpen ? "on" : ""}`} role="menu" aria-label="Tabs" inert={!isOpen}
        style={{ position: "absolute", zIndex: 5, top: 0, left: 0, width: closed.length ? 260 : 200, boxSizing: "border-box", borderRadius: 16, padding: 6, outline: "none" }}
      >
        {parts.map((it) => (
          <button key={it} type="button" role="menuitem" className="opt" onClick={() => { close(); at.showPanel(true, it); }}>
            <TabIcon of={it} size={15} /><span className="cut">{it}</span>
          </button>
        ))}
        {parts.length > 0 && closed.length > 0 && <div className="sepl" />}
        {closed.map((it) => (
          <button key={it.name} type="button" role="menuitem" className="opt" title={it.about ? spelled(it.about) : undefined} onClick={() => { close(); at.canvases.opens(it.name); }}>
            <Ui of={iconOf(it)} size={15} /><span className="cut">{at.canvases.titleOf(it)}</span>
          </button>
        ))}
      </div>
    </>
  );
}
