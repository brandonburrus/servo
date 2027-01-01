import type * as Servo from "servo-protocol";
import { Fragment, useEffect, useLayoutEffect, useRef, useState, useSyncExternalStore } from "react";
import guides from "../design/guides.json";
import { type Conversation, type Tab, TABS, canvasOf, canvasTab, tabOf, widgetOf } from "../model/conversation";
import type { Host } from "../model/host";
import type { Place } from "../model/place";
import { hasRoomForPanel, QUESTION, type Room, panelBeside, panelMost } from "../model/room";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { sentence } from "../model/words";
import { Agents, liveCount } from "./Agents";
import { CanvasIcons, CanvasTabIcon, CanvasMenu, CanvasPages } from "./Canvas";
import { Changes } from "./Changes";
import { Files } from "./Files";
import { FlowPanel } from "./FlowRun";
import { dragEdge } from "./grip";
import { Icon, Line, Ui } from "./icons";
import { Pulls } from "./Pulls";
import { Runs, TerminalPane } from "./Terminal";
import { Web } from "./Web";
import { Segments } from "./Segments";
import { SidePane } from "./Side";
import { WidgetPage } from "./Widgets";

/** `least` is what the owner can make it. In a small window it is `small`, whatever they chose. */
const WIDTH = { usual: 620, least: 400, small: 360 };
/** What it leaves: the sidebar, and as much of the conversation as can be read well, or more until the owner drags it. */
const TALK = { least: 400, usual: 508 };
/** So long a side question slides, with a frame or two to spare. */
const SLIDES = 320;
const WIDE = "M10 2h4v4M14 2l-4.67 4.67M2 14l4.67 -4.67M6 14h-4v-4";
const NARROW = "M9.33 6.67l4.67 -4.67M13.33 6.67h-4v-4M2 14l4.67 -4.67M2.67 9.33h4v4";

/** The icon of each part. One that needs a place beside the conversation adds its name to `TABS`. */
const ICONS = { Workflow: "workflow", Files: "files", Changes: "file-diff", Terminal: "terminal", Agents: "diamond", Browser: "globe", "Pull requests": "git-pull-request" } as const satisfies Record<(typeof TABS)[number], string>;
const TabIcon = ({ of }: { of: keyof typeof ICONS | null }) => of === "Workflow" ? <Line d={guides.workflow} size={14} /> : <Ui of={of ? ICONS[of] : "widget"} size={14} />;

/** Leaves the tabs as many of their names as there is room for beside the buttons at the end, however many tabs there are. */
function fitTabs(top: HTMLElement | null) {
  const row = top?.firstElementChild;
  // One that is not laid out keeps what it has.
  if (!top || !row?.clientWidth) return;
  const was = top.dataset.fit;
  for (const fit of ["0", "1", "2"]) {
    top.dataset.fit = fit;
    if (row.scrollWidth <= row.clientWidth) break;
  }
  if (top.dataset.fit !== was) showTab(top);
}

/** Where not even the icons all have room, they can be scrolled, and the one that is on is in view. */
function showTab(top: HTMLElement | null) {
  const [tabs, on] = [top?.querySelector<HTMLElement>(".tabs"), top?.querySelector<HTMLElement>(".sg.on")];
  if (!tabs || !on) return;
  tabs.scrollLeft = Math.min(on.offsetLeft - 2, Math.max(tabs.scrollLeft, on.offsetLeft + on.offsetWidth + 2 - tabs.clientWidth));
}

/** The side panel, which can also take the whole window. The conversation keeps its place under it. */
export function Panel({ at, place, host, isOpen, question, widen, isWide, hasSide, side, look, opensFormatted, showsIgnored, showIgnored, flipWide, hide }: {
  /** How wide the sidebar is, 0 while it is hidden. */
  side: number;
  /** What the colors and the fonts are now. */
  look: string;
  showsIgnored: boolean; showIgnored: (is: boolean) => void;
  /** Where a side question is, while one is open. */
  question: Room | null;
  /** Make the column of a side question this wide, or as wide as at first. */
  widen: (to: number | null) => void;
  at: Conversation; place: Place; host: Host; isOpen: boolean; isWide: boolean; hasSide: boolean; opensFormatted: boolean; flipWide: () => void; hide: () => void;
}) {
  const own = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(() => Number(localStorage.getItem("panel")) || null);
  const { panelTab: tab, browser, terminals } = useStore(at);
  useStore(at.repository);
  const widgets = useStore(at.widgets);
  const canvases = useStore(at.canvases);
  const tabs: { id: Tab; name: string; icon: keyof typeof ICONS | null; canvas?: Servo.CanvasFacts }[] = [
    ...TABS.filter((it) => at.hasTab(it)).map((it) => ({ id: it, name: it, icon: it })),
    ...widgets.tabs.map((it) => ({ id: tabOf(it.name), name: sentence(spelled(it.page!.title)), icon: null })),
    ...canvases.open.map((it) => ({ id: canvasTab(it.name), name: canvases.titleOf(it), icon: null, canvas: it })),
  ];
  const canvas = canvasOf(tab);
  /** The canvas whose icon is being chosen. */
  const [dressed, setDressed] = useState<string | null>(null);
  const widget = widgetOf(tab);
  const isRunning = useSyncExternalStore(terminals ? terminals.subscribe : nobody, () => !!terminals?.running.length);
  const count = liveCount(at);
  // Once it was open, it stays drawn, so that it is still there while it slides away.
  const wasOpen = useRef(isOpen);
  if (isOpen) wasOpen.current = true;

  const top = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => fitTabs(top.current));
  useLayoutEffect(() => showTab(top.current), [tab]);
  const isDrawn = wasOpen.current;
  useLayoutEffect(() => {
    if (!isDrawn) return;
    const sizes = new ResizeObserver(() => fitTabs(top.current));
    sizes.observe(top.current!);
    return () => sizes.disconnect();
  }, [isDrawn]);

  const isCovered = question?.is === "over";
  const beside = question?.is === "beside" ? question.width : 0;
  const drag = (event: React.PointerEvent) =>
    dragEdge(event, own.current!.offsetWidth, (to) => {
      const most = beside ? panelMost(window.innerWidth, side, beside) : Math.max(WIDTH.small, window.innerWidth - side - TALK.least);
      const next = Math.min(most, Math.max(WIDTH.least, to));
      setWidth(next);
      return next;
    }, (last) => localStorage.setItem("panel", String(last)));
  // As wide as at first, it is the same with the sidebar and without it.
  const left = width === null ? `var(--sw) - ${TALK.usual}px` : `${hasSide ? "var(--sw)" : "0px"} - ${TALK.least}px`;
  const isShown = isOpen && hasRoomForPanel(window.innerWidth);
  const wideName = isWide ? "Back to the conversation" : tab === "Browser" ? "Browse in the whole window" : "Review in the whole window";
  const usual = beside ? panelBeside(width ?? WIDTH.usual, hasSide, beside) : `min(${width ?? WIDTH.usual}px, max(${WIDTH.small}px, 100vw - ${left}))`;
  const whole = `calc(100vw - ${hasSide ? "var(--sw)" : "0px"} - ${16 + beside}px)`;
  // A page of the browser lies over the app, so it comes back once the question is out of its way.
  const [isClear, setClear] = useState(!isCovered);
  useEffect(() => {
    if (isCovered) return setClear(false);
    const timer = setTimeout(() => setClear(true), SLIDES);
    return () => clearTimeout(timer);
  }, [isCovered]);
  // It keeps its width while it slides away.
  const asked = useRef(`${QUESTION.usual - 8}px`);
  if (question) asked.current = beside ? `${beside - 8}px` : !isShown ? "min(420px, calc(100% - 16px))" : isWide ? whole : `calc(${usual} - 8px)`;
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
            <div className="ptop" ref={top}>
              <div className="strip" data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 8, height: "calc(var(--strip) - 16px)", marginBottom: 2, padding: `0 9px 0 ${isWide && !hasSide ? "var(--clear)" : "12px"}` }}>
                <Segments label="Show" className="segs tabs">
                  {tabs.map(({ id: it, name, icon, canvas: page }) => (
                    <Fragment key={it}>
                    <button type="button" title={name} className={`sg ${tab === it ? "on" : ""} ${(it === "Browser" && at.hasNewBrowser) || (page && canvases.hasNews(page.name)) ? "isnew" : ""} ${page && tab === it ? "hasx" : ""}`}
                      onContextMenu={(event) => page && (event.preventDefault(), setDressed(page.name))}
                      onAuxClick={(event) => page && event.button === 1 && canvases.closes(page.name)} aria-pressed={tab === it} onClick={() => {
                      // Once more, and it goes from one of them to the list.
                      if (it === "Pull requests" && it === tab) at.pulls.show(null);
                      at.showPanel(true, it);
                    }}>
                      <span style={{ display: "flex", marginRight: 5 }}>{it === "Terminal" && isRunning ? <Runs name="Something runs in it" /> : page ? <CanvasTabIcon of={page} change={tab === it ? () => setDressed(page.name) : null} /> : <TabIcon of={icon} />}</span><span className="nm">{name}</span>
                      {it === "Agents" && count > 0 && <span className="cnt" style={{ marginLeft: 6 }}>{count}</span>}
                    </button>
                    {page && tab === it && <button type="button" className="cvx" aria-label={`Close ${name}`} title="Close" onClick={() => canvases.closes(page.name)}><Icon of="X" /></button>}
                    </Fragment>
                  ))}
                </Segments>
                <CanvasMenu at={at} />
                {dressed !== null && <CanvasIcons canvases={canvases} name={dressed} tab={() => top.current?.querySelectorAll(".tabs > .sg")[tabs.findIndex((it) => it.canvas?.name === dressed)]} close={() => setDressed(null)} />}
                <span style={{ flex: 1 }} data-tauri-drag-region />
                {isWide && <Attached at={at} press={flipWide} />}
                <button type="button" className={`ib ${isWide ? "on" : ""}`} aria-label={wideName} title={wideName} aria-pressed={isWide} data-wide onClick={flipWide} style={{ margin: "0 -6px 0 -4px" }}>
                  <Line d={isWide ? NARROW : WIDE} size={15} />
                </button>
                <button type="button" className="ib" aria-label="Hide the side panel" title="Hide the side panel  ⌥⌘B" aria-pressed onClick={hide}><Icon of="PANEL" /></button>
              </div>
            </div>
            {canvas !== null ? null
            : widget !== null ? <WidgetPage key={widget} at={at} name={widget} />
            : tab === "Files" ? <Files at={at} host={host} isOpen={isOpen} {...{ opensFormatted, showsIgnored, showIgnored }} />
            : tab === "Agents" ? <Agents at={at} place={place} isOpen={isOpen} leaveWide={() => isWide && flipWide()} />
            : tab === "Workflow" ? <FlowPanel at={at} place={place} isOpen={isOpen} isWide={isWide} open={(agent) => { if (isWide) flipWide(); place.enter(agent); }} />
            : tab === "Pull requests" ? <Pulls {...{ at, place, host, isOpen, isWide }} />
            : tab === "Terminal" && terminals ? <TerminalPane at={at} terminals={terminals} look={look} />
            : tab === "Browser" && browser ? <Web at={at} browser={browser} host={host} isInView={isOpen && !isCovered && isClear} isWide={isWide} flipWide={flipWide} />
            : <Changes at={at} place={place} host={host} isWide={isWide} isOpen={isOpen} />}
          </>
        )}
        <CanvasPages at={at} host={host} front={wasOpen.current ? canvas : null} />
      </aside>
      {isOpen && !isWide && !isCovered && <div className="grip" onPointerDown={drag} onDoubleClick={() => {
        localStorage.removeItem("panel");
        setWidth(null);
      }} />}
    </div>
    <div className="slot asp" style={{ width: beside }}>
      {beside > 0 && <div className="grip" onPointerDown={(event) => dragEdge(event, beside, (to) => (widen(to), to), widen)} onDoubleClick={() => widen(null)} />}
    </div>
    <SidePane
      at={at} isAlone={isCovered && !isShown} isFirst={isCovered && isShown && isWide && !hasSide} isLate={beside > 0 && isShown && tab === "Browser"}
      width={asked.current}
    />
    </>
  );
}

const nobody = () => () => {};

/** How much waits in the message, which the whole window hides. */
function Attached({ at, press }: { at: Conversation; press: () => void }) {
  const { attachedCount } = useStore(at);
  return attachedCount > 0 ? <button type="button" className="tx" onClick={press}><Icon of="CLIP" />{attachedCount} in your message</button> : null;
}
