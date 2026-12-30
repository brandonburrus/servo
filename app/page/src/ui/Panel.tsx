import { useRef, useState } from "react";
import { type Conversation, type Tab, TABS } from "../model/conversation";
import type { Host } from "../model/host";
import type { Place } from "../model/place";
import { useStore } from "../model/store";
import { Agents, liveCount } from "./Agents";
import { Changes } from "./Changes";
import { Files } from "./Files";
import { Icon, Line, Ui } from "./icons";
import { Web } from "./Web";
import { Segments } from "./Segments";
import { SidePane } from "./Side";

/** `least` is what the owner can make it. In a small window it is `small`, whatever they chose. */
const WIDTH = { usual: 620, least: 400, small: 360 };
/** What it leaves: the sidebar, and as much of the conversation as can be read well, or more until the owner drags it. */
const SIDEBAR = 272;
const TALK = { least: 400, usual: 508 };
const WIDE = "M10 2h4v4M14 2l-4.67 4.67M2 14l4.67 -4.67M6 14h-4v-4";
const NARROW = "M9.33 6.67l4.67 -4.67M13.33 6.67h-4v-4M2 14l4.67 -4.67M2.67 9.33h4v4";

/** The icon of each part. One that needs a place beside the conversation adds its name to `TABS`. */
const ICONS = { Files: "files", Changes: "file-diff", Agents: "diamond", Browser: "globe" } as const satisfies Record<Tab, string>;

/** The side panel, which can also take the whole window. The conversation keeps its place under it. */
export function Panel({ at, place, host, isOpen, isCovered, isWide, hasSide, opensFormatted, flipWide, hide }: {
  /** `isCovered` says that a side question stands over it, or in its place. */
  at: Conversation; place: Place; host: Host; isOpen: boolean; isCovered: boolean; isWide: boolean; hasSide: boolean; opensFormatted: boolean; flipWide: () => void; hide: () => void;
}) {
  const own = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(() => Number(localStorage.getItem("panel")) || null);
  const { panelTab: tab, browser } = useStore(at);
  const tabs = TABS.filter((it) => it !== "Browser" || browser);
  const count = liveCount(at);
  // Once it was open, it stays drawn, so that it is still there while it slides away.
  const wasOpen = useRef(isOpen);
  if (isOpen) wasOpen.current = true;

  const drag = (event: React.PointerEvent) => {
    const it = event.currentTarget;
    const from = own.current!.offsetWidth;
    it.setPointerCapture(event.pointerId);
    let next: number | null = null;
    const move = (to: PointerEvent) => {
      const most = Math.max(WIDTH.small, window.innerWidth - (hasSide ? SIDEBAR : 0) - TALK.least);
      next = Math.min(most, Math.max(WIDTH.least, from + event.clientX - to.clientX));
      setWidth(next);
    };
    it.addEventListener("pointermove", move as EventListener);
    it.addEventListener("lostpointercapture", () => {
      it.removeEventListener("pointermove", move as EventListener);
      if (next !== null) localStorage.setItem("panel", String(next));
    }, { once: true });
  };
  const left = width === null ? SIDEBAR + TALK.usual : (hasSide ? SIDEBAR : 0) + TALK.least;
  const wideName = isWide ? "Back to the conversation" : tab === "Browser" ? "Browse in the whole window" : "Review in the whole window";
  const usual = `min(${width ?? WIDTH.usual}px, max(${WIDTH.small}px, 100vw - ${left}px))`;
  const whole = `calc(100vw - ${hasSide ? 288 : 16}px)`;
  return (
    <>
    <div
      ref={own} className={`slot panel ${isOpen ? "" : "shut"} ${isWide ? "wide" : ""}`}
      style={{ flex: "none", position: "relative", "--pw": usual } as React.CSSProperties}
    >
      <aside
        className={`pane ${isCovered ? "hid" : ""}`} aria-label="Side panel" inert={!isOpen || isCovered}
        style={{
          position: "absolute", top: 8, bottom: 8, right: 8, boxSizing: "border-box", borderRadius: "var(--corner)",
          width: isWide ? whole : "calc(var(--pw) - 8px)", display: "flex", flexDirection: "column", overflow: "hidden",
        }}
      >
        {wasOpen.current && (
          <>
            <div style={{ containerType: "inline-size", containerName: "ptop" }}>
              <div className="strip" data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 8, height: "calc(var(--strip) - 16px)", marginBottom: 2, padding: `0 9px 0 ${isWide && !hasSide ? "var(--clear)" : "12px"}` }}>
                <Segments label="Show">
                  {tabs.map((it) => (
                    <button key={it} type="button" className={`sg ${tab === it ? "on" : ""}`} aria-pressed={tab === it} onClick={() => at.showPanel(true, it)}>
                      <span style={{ display: "flex", marginRight: 5 }}><Ui of={ICONS[it]} size={14} /></span><span className="nm">{it}</span>
                      {it === "Agents" && count > 0 && <span className="cnt" style={{ marginLeft: 6 }}>{count}</span>}
                    </button>
                  ))}
                </Segments>
                <span style={{ flex: 1 }} data-tauri-drag-region />
                {isWide && <Attached at={at} press={flipWide} />}
                <button type="button" className={`ib ${isWide ? "on" : ""}`} aria-label={wideName} title={wideName} aria-pressed={isWide} data-wide onClick={flipWide} style={{ margin: "0 -6px 0 -4px" }}>
                  <Line d={isWide ? NARROW : WIDE} size={15} />
                </button>
                <button type="button" className="ib" aria-label="Hide the side panel" title="Hide the side panel  ⌥⌘B" aria-pressed onClick={hide}><Icon of="PANEL" /></button>
              </div>
            </div>
            {tab === "Files" ? <Files at={at} host={host} isOpen={isOpen} opensFormatted={opensFormatted} />
            : tab === "Agents" ? <Agents at={at} place={place} isOpen={isOpen} leaveWide={() => isWide && flipWide()} />
            : tab === "Browser" && browser ? <Web at={at} browser={browser} host={host} isInView={isOpen && !isCovered} isWide={isWide} flipWide={flipWide} />
            : <Changes at={at} host={host} isWide={isWide} isOpen={isOpen} />}
          </>
        )}
      </aside>
      {isOpen && !isWide && !isCovered && <div className="grip" onPointerDown={drag} onDoubleClick={() => {
        localStorage.removeItem("panel");
        setWidth(null);
      }} />}
    </div>
    <div className={`slot asp ${isCovered && !isOpen ? "on" : ""}`} aria-hidden />
    <SidePane at={at} isFirst={isOpen && isWide && !hasSide} width={!isOpen ? "min(420px, calc(100% - 16px))" : isWide ? whole : `calc(${usual} - 8px)`} />
    </>
  );
}

/** How much waits in the message, which the whole window hides. */
function Attached({ at, press }: { at: Conversation; press: () => void }) {
  const { attachedCount } = useStore(at);
  return attachedCount > 0 ? <button type="button" className="tx" onClick={press}><Icon of="CLIP" />{attachedCount} in your message</button> : null;
}
