import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { addressOf, shortAddress } from "../model/address";
import type { BrowserHost, Opening, Seen } from "../model/host";
import { Icon, Line, Ui } from "./icons";
import lucide from "../design/lucide.json";

const WIDTH = 480;
const RADIUS = 18;
/** What of the page takes every click while it is open. */
const COVERS = ".pop.on,dialog[open]";

/**
 * The side panel with the browser. The design has no such tab yet, so this is only the frame of the
 * panel with a plain bar.
 */
export function Browser({ host, isOpen, hide }: { host: BrowserHost; isOpen: boolean; hide: () => void }) {
  const [seen, setSeen] = useState<Seen | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [typed, setTyped] = useState<string | null>(null);
  const [hasMenu, setMenu] = useState(false);
  const room = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLInputElement>(null);
  const said = problem ?? seen?.problem ?? null;
  const isShown = isOpen && !!seen && !said;
  useOpening(host, room, isShown);

  const open = async () => {
    const address = addressOf(typed ?? "");
    if (!address) return setProblem("This is not an address");
    setProblem(null);
    setTyped(null);
    field.current?.blur();
    try {
      await host.open(address, setSeen);
    } catch (error) {
      setProblem(String(error));
    }
  };
  const act = (step: "back" | "forward" | "reload" | "stop") => () => {
    setProblem(null);
    setMenu(false);
    host.step(step);
  };
  useEffect(() => {
    if (isOpen && !seen) field.current?.focus();
  }, [isOpen, seen]);

  return (
    <div className={`slot panel ${isOpen ? "" : "shut"}`} style={{ flex: "none", position: "relative", "--pw": `${WIDTH}px` } as React.CSSProperties}>
      <aside
        className="pane web" aria-label="Side panel" inert={!isOpen}
        style={{ position: "absolute", top: 8, bottom: 8, right: 8, width: "calc(var(--pw) - 8px)", boxSizing: "border-box", borderRadius: RADIUS, display: "flex", flexDirection: "column" }}
      >
        <div className="top">
          <div style={{ display: "flex", alignItems: "center", gap: 8, padding: "6px 9px 8px 12px" }}>
            <div className="well segs" role="group" aria-label="Show">
              <button type="button" className="sg on" aria-pressed>
                <span style={{ display: "flex", marginRight: 5 }}><Line d={lucide.globe} size={14} /></span>Browser
              </button>
            </div>
            <span style={{ flex: 1 }} />
            <button type="button" className="ib" aria-label="Hide the side panel" title="Hide the side panel" aria-pressed onClick={hide}><Icon of="PANEL" /></button>
          </div>
          <form className="bar" onSubmit={(it) => { it.preventDefault(); void open(); }}>
            <button type="button" className="ib sm" aria-label="Page back" title="Back" disabled={!seen?.canGoBack} onClick={act("back")}><Icon of="BACK" /></button>
            <button type="button" className="ib sm" aria-label="Page forward" title="Forward" disabled={!seen?.canGoForward} onClick={act("forward")}><Icon of="NEXT" /></button>
            {seen?.isLoading
              ? <button type="button" className="ib sm" aria-label="Stop loading" title="Stop loading" onClick={act("stop")}><Icon of="X" /></button>
              : <button type="button" className="ib sm" aria-label="Load again" title="Load again" disabled={!seen} onClick={act("reload")}><Ui of="refresh-cw" size={14} /></button>}
            <input
              ref={field} type="text" className="well" aria-label="Address" placeholder="Address" spellCheck={false} autoComplete="off"
              value={typed ?? shortAddress(seen?.address ?? "")} style={{ margin: "0 4px" }}
              onFocus={(it) => { setTyped(seen?.address ?? ""); requestAnimationFrame(() => it.target.select()); }}
              onChange={(it) => setTyped(it.target.value)} onBlur={() => setTyped(null)}
            />
            <button type="button" className="ib sm" aria-label="More" title="More" aria-expanded={hasMenu} onClick={() => setMenu(!hasMenu)}><Ui of="ellipsis" size={15} /></button>
          </form>
        </div>
        <div ref={room} className="room">
          {!isShown && (
            <div className="empty">
              <b>{said ? "The page didn't open" : "No page is open"}</b>
              <span>{said ?? "Type an address above."}</span>
            </div>
          )}
        </div>
        {hasMenu && <button type="button" className="veil" aria-label="Close" onClick={() => setMenu(false)} />}
        <div
          className={`glass pop tr ${hasMenu ? "on" : ""}`} role="group" aria-label="More for this page" inert={!hasMenu}
          style={{ position: "absolute", top: 80, right: 10, width: 220, boxSizing: "border-box", borderRadius: 14, padding: 6 }}
        >
          <button type="button" className="opt" disabled={!seen} onClick={act("reload")}><Ui of="refresh-cw" size={15} stroke={1.4} color="var(--dim)" />Load again</button>
          <button
            type="button" className="opt" disabled={!seen}
            onClick={() => { void navigator.clipboard.writeText(seen!.address); setMenu(false); }}
          ><Ui of="copy" size={15} stroke={1.4} color="var(--dim)" />Copy the address</button>
        </div>
      </aside>
    </div>
  );
}

/** Keep the browser where the room for it is, and cut the window's color out above it. */
function useOpening(host: BrowserHost, room: React.RefObject<HTMLDivElement | null>, isShown: boolean) {
  const last = useRef("");
  const see = useCallback(() => {
    const at = room.current!.getBoundingClientRect();
    const place: Opening = {
      x: at.x, y: at.y, width: at.width, height: at.height, radius: RADIUS,
      isShown, isCovered: !!document.querySelector(COVERS),
    };
    const now = JSON.stringify(place);
    if (now === last.current) return;
    last.current = now;
    host.place(place);
    const base = document.querySelector<HTMLElement>(".win>.base")!;
    base.style.clipPath = isShown ? cutOut(place) : "";
  }, [host, room, isShown]);

  useLayoutEffect(() => {
    see();
    const size = new ResizeObserver(see);
    size.observe(room.current!);
    size.observe(document.documentElement);
    const opened = new MutationObserver(see);
    opened.observe(document.body, { subtree: true, childList: true, attributeFilter: ["class", "open"] });
    // The panel slides, and nothing tells where it is on the way.
    let frame = 0;
    const slot = room.current!.closest(".slot")!;
    const follow = () => {
      see();
      frame = slot.getAnimations({ subtree: true }).length ? requestAnimationFrame(follow) : 0;
    };
    const slid = () => { if (!frame) follow(); };
    document.addEventListener("transitionrun", slid);
    return () => {
      size.disconnect();
      opened.disconnect();
      document.removeEventListener("transitionrun", slid);
      cancelAnimationFrame(frame);
    };
  }, [see, room]);
}

/** Everything but a box whose lower corners are round. */
const cutOut = ({ x, y, width, height, radius: r }: Opening) =>
  `path(evenodd,"M0 0H99999V99999H0ZM${x} ${y}h${width}v${height - r}a${r} ${r} 0 0 1 ${-r} ${r}h${2 * r - width}a${r} ${r} 0 0 1 ${-r} ${-r}Z")`;
