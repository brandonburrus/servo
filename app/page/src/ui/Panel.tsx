import { useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Host } from "../model/host";
import { useStore } from "../model/store";
import { Changes } from "./Changes";
import { Icon, Line, Ui } from "./icons";
import { Web } from "./Web";

const WIDTH = { usual: 620, least: 400, most: 860 };
const WIDE = "M10 2h4v4M14 2l-4.67 4.67M2 14l4.67 -4.67M6 14h-4v-4";
const NARROW = "M9.33 6.67l4.67 -4.67M13.33 6.67h-4v-4M2 14l4.67 -4.67M2.67 9.33h4v4";

/** What it can show. Each part of the app that needs a place beside the conversation adds its own here. */
const TABS = [{ name: "Changes", icon: "file-diff" }, { name: "Browser", icon: "globe" }] as const;

/** The side panel, which can also take the whole window. The conversation keeps its place under it. */
export function Panel({ at, host, isOpen, isWide, hasSide, flipWide, hide }: {
  at: Conversation; host: Host; isOpen: boolean; isWide: boolean; hasSide: boolean; flipWide: () => void; hide: () => void;
}) {
  const own = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(() => Number(localStorage.getItem("panel")) || WIDTH.usual);
  const { tab, browser } = useStore(at);
  const tabs = TABS.filter((it) => it.name !== "Browser" || browser);
  // Once it was open, it stays drawn, so that it is still there while it slides away.
  const wasOpen = useRef(isOpen);
  if (isOpen) wasOpen.current = true;

  const drag = (event: React.PointerEvent) => {
    const it = event.currentTarget;
    const from = own.current!.offsetWidth;
    it.setPointerCapture(event.pointerId);
    let next = from;
    const move = (to: PointerEvent) => {
      next = Math.min(WIDTH.most, Math.max(WIDTH.least, from + event.clientX - to.clientX));
      setWidth(next);
    };
    it.addEventListener("pointermove", move as EventListener);
    it.addEventListener("lostpointercapture", () => {
      it.removeEventListener("pointermove", move as EventListener);
      localStorage.setItem("panel", String(next));
    }, { once: true });
  };
  const wideName = isWide ? "Back to the conversation" : tab === "Browser" ? "Browse in the whole window" : "Review in the whole window";
  return (
    <div
      ref={own} className={`slot panel ${isOpen ? "" : "shut"} ${isWide ? "wide" : ""}`}
      style={{ flex: "none", position: "relative", "--pw": `min(${width}px, max(360px, 100vw - 780px))` } as React.CSSProperties}
    >
      <aside
        className="pane" aria-label="Side panel" inert={!isOpen}
        style={{
          position: "absolute", top: 8, bottom: 8, right: 8, boxSizing: "border-box", borderRadius: "var(--corner)",
          width: isWide ? `calc(100vw - ${hasSide ? 288 : 16}px)` : "calc(var(--pw) - 8px)", display: "flex", flexDirection: "column", overflow: "hidden",
        }}
      >
        {wasOpen.current && (
          <>
            <div style={{ containerType: "inline-size", containerName: "ptop" }}>
              <div data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 8, padding: `6px 9px 8px ${isWide && !hasSide ? 82 : 12}px` }}>
                <div className="well segs" role="group" aria-label="Show">
                  {tabs.map((it) => (
                    <button key={it.name} type="button" className={`sg ${tab === it.name ? "on" : ""}`} aria-pressed={tab === it.name} onClick={() => at.showTab(it.name)}>
                      <span style={{ display: "flex", marginRight: 5 }}><Ui of={it.icon} size={14} /></span><span className="nm">{it.name}</span>
                    </button>
                  ))}
                </div>
                <span style={{ flex: 1 }} data-tauri-drag-region />
                {isWide && <Attached at={at} press={flipWide} />}
                <button type="button" className={`ib ${isWide ? "on" : ""}`} aria-label={wideName} title={wideName} aria-pressed={isWide} data-wide onClick={flipWide} style={{ margin: "0 -6px 0 -4px" }}>
                  <Line d={isWide ? NARROW : WIDE} size={15} />
                </button>
                <button type="button" className="ib" aria-label="Hide the side panel" title="Hide the side panel  ⌥⌘B" aria-pressed onClick={hide}><Icon of="PANEL" /></button>
              </div>
            </div>
            {tab === "Changes" && <Changes at={at} host={host} isWide={isWide} isOpen={isOpen} />}
            {tab === "Browser" && browser && <Web at={at} browser={browser} host={host} isInView={isOpen} isWide={isWide} flipWide={flipWide} />}
          </>
        )}
      </aside>
      {isOpen && !isWide && <div className="grip" onPointerDown={drag} onDoubleClick={() => {
        localStorage.removeItem("panel");
        setWidth(WIDTH.usual);
      }} />}
    </div>
  );
}

/** How much waits in the message, which the whole window hides. */
function Attached({ at, press }: { at: Conversation; press: () => void }) {
  const { attachedCount } = useStore(at);
  return attachedCount > 0 ? <button type="button" className="tx" onClick={press}><Icon of="CLIP" />{attachedCount} in your message</button> : null;
}
