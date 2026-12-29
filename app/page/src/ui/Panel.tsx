import { Icon } from "./icons";

const WIDTH = 480;

/** The side panel. Nothing is in it yet. */
export const Panel = ({ isOpen, hide }: { isOpen: boolean; hide: () => void }) => (
  <div className={`slot panel ${isOpen ? "" : "shut"}`} style={{ flex: "none", position: "relative", "--pw": `${WIDTH}px` } as React.CSSProperties}>
    <aside
      className="pane" aria-label="Side panel" inert={!isOpen}
      style={{ position: "absolute", top: 8, bottom: 8, right: 8, width: "calc(var(--pw) - 8px)", boxSizing: "border-box", borderRadius: 18 }}
    >
      <div style={{ display: "flex", justifyContent: "flex-end", padding: "6px 9px 8px 12px" }}>
        <button type="button" className="ib" aria-label="Hide the side panel" title="Hide the side panel" aria-pressed onClick={hide}><Icon of="PANEL" /></button>
      </div>
      <div className="page"><p>Nothing is in this panel yet.</p></div>
    </aside>
  </div>
);
