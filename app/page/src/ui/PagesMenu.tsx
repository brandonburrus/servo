import { type ReactNode, useEffect, useRef } from "react";
import guides from "../design/guides.json";
import type { Desk } from "../model/desk";
import type { Page, Place } from "../model/place";
import { FOOT, type FootPage } from "../model/sidebar";
import { useStore } from "../model/store";
import { Line, Ui } from "./icons";
import { goesThrough } from "./menu-keys";
import { useMenuKeys } from "./RowMenu";

const PAGES: Record<FootPage, { name: string; icon: (size?: number) => ReactNode }> = {
  automations: { name: "Automations", icon: (size) => <Ui of="alarm-clock" size={size ?? 16} stroke={1.4} /> },
  workflows: { name: "Workflows", icon: (size) => <Line d={guides.workflow} size={size ?? 16} stroke={1.4} /> },
  memory: { name: "Memory", icon: (size) => <Ui of="brain" size={size ?? 16} stroke={1.4} /> },
  reflection: { name: "Reflection", icon: (size) => <Ui of="sprout" size={size ?? 16} stroke={1.4} /> },
  usage: { name: "Usage", icon: (size) => <Ui of="chart-column" size={size ?? 16} stroke={1.4} /> },
};
export const pageNamed = (is: Page["is"]) => PAGES[is].name;
export const pageIcon = (is: Page["is"]) => PAGES[is].icon();

/** How much waits in `page`, drawn alike for all of them. What it waits for is in its hint. */
function Count({ desk, page }: { desk: Desk; page: FootPage }) {
  const [{ needing }, memories, reflection] = [useStore(desk.automations), useStore(desk.memories), useStore(desk.reflection)];
  if (page === "automations") return needing > 0 && <span className="pgn" role="img" title={needing === 1 ? "Needs you" : "Need you"} aria-label={`${needing} ${needing === 1 ? "needs" : "need"} you`}>{needing}</span>;
  const count = page === "memory" ? memories.count : page === "reflection" ? reflection.count : 0;
  return count > 0 && <span className="pgn" title="To decide">{count}</span>;
}

/** The button that pins a page or puts it back. It takes the place of the count under the pointer. */
const Pin = ({ desk, page, done }: { desk: Desk; page: FootPage; done: () => void }) => {
  const is = desk.isInFoot(page);
  return (
    <button
      type="button" className="ib pgp" aria-label={`${is ? "Unpin" : "Pin"} ${PAGES[page].name}`} title={is ? "Unpin. It goes back into the menu" : "Pin to the sidebar"}
      onClick={() => { desk.toggleFoot(page); done(); }}
    >
      <Ui of={is ? "pin-off" : "pin"} size={14} stroke={1.4} />
    </button>
  );
};

/** The bottom of the sidebar: a row for each page that the owner pinned, and the settings, with the button for the menu of the others across from them. */
export function Foot({ desk, place, isOpen, open: openMenu }: { desk: Desk; place: Place; isOpen: boolean; open: () => void }) {
  const { needing } = useStore(desk.automations);
  const button = useRef<HTMLButtonElement>(null);
  const pinned = FOOT.filter(desk.isInFoot);
  const others = FOOT.filter((it) => !desk.isInFoot(it));
  const at = place.page?.is;
  /** How much waits on them. */
  const count = () => {
    void desk.memories.read();
    void desk.reflection.read();
  };
  const isCounted = desk.isInFoot("memory") || desk.isInFoot("reflection");
  useEffect(() => {
    if (isCounted) count();
  }, [isCounted]);
  const row = (page: FootPage) => (
    <div key={page} className="pgr">
      <button type="button" className={`tx t13 at-nav ${at === page ? "on" : ""}`} aria-current={at === page ? "page" : undefined} onClick={() => place.toPage({ is: page })}>
        {PAGES[page].icon()}<span style={{ flex: 1, textAlign: "left" }}>{PAGES[page].name}</span>
        <Count desk={desk} page={page} />
      </button>
      <Pin desk={desk} page={page} done={() => button.current?.focus()} />
    </div>
  );
  // What needs the owner is not hidden in a menu.
  const calls = others.includes("automations") ? needing : 0;
  return (
    <>
      {pinned.map(row)}
      <div className="pgl">
        <button type="button" className="tx t13 at-nav" onClick={() => desk.host.openSettings()}>
          <Ui of="settings" stroke={1.4} /><span style={{ flex: 1, textAlign: "left" }}>Settings</span>
        </button>
        {others.length > 0 && (
          <button
            ref={button} type="button" className={`ib rf-grid ${isOpen || others.some((it) => it === at) ? "on" : ""} ${calls ? "has" : ""}`}
            aria-label={calls ? `More pages, ${calls} ${calls === 1 ? "automation needs" : "automations need"} you` : "More pages"} title={calls ? `${calls} ${calls === 1 ? "automation needs" : "automations need"} you` : others.map((it) => PAGES[it].name).join(", ")}
            aria-haspopup="menu" aria-expanded={isOpen} onPointerEnter={count} onFocus={count} onClick={openMenu}
          >
            {calls > 0 && <span className="pgn" aria-hidden>{calls}</span>}
            <Ui of="ellipsis-vertical" />
          </button>
        )}
      </div>
    </>
  );
}

/** The pages that are not pinned, above the button at the bottom of the sidebar. */
export function PagesMenu({ desk, place, isOpen, close }: { desk: Desk; place: Place; isOpen: boolean; close: () => void }) {
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  const others = FOOT.filter((it) => !desk.isInFoot(it));
  /** `→` goes to the pin of a row and `←` back. The other keys go through the rows, as in every menu. */
  const press = (event: React.KeyboardEvent) => {
    const row = document.activeElement?.closest(".pgr");
    const isAside = event.key === "ArrowRight";
    if (isAside || event.key === "ArrowLeft") {
      row?.querySelector<HTMLElement>(isAside ? ".pgp" : ".opt")?.focus();
      return event.preventDefault();
    }
    const all = [...keys.ref.current!.querySelectorAll<HTMLElement>(".opt")];
    if (event.key === "ArrowDown" || event.key === "ArrowUp") row?.querySelector<HTMLElement>(".opt")?.focus();
    goesThrough(event, all);
  };
  return (
    <div ref={keys.ref} tabIndex={-1} onKeyDown={press} className={`glass pop rf-pages ${isOpen ? "on" : ""}`} role="menu" aria-label="Pages" inert={!isOpen} style={{ outline: "none" }}>
      {others.map((page) => (
        <div key={page} className="pgr" role="none">
          <button type="button" className="opt" role="menuitem" aria-current={place.page?.is === page ? "page" : undefined} onClick={() => { close(); place.toPage({ is: page }); }}>
            <span style={{ display: "flex", color: "var(--dim)" }}>{PAGES[page].icon(15)}</span><span style={{ flex: 1, textAlign: "left" }}>{PAGES[page].name}</span>
            <Count desk={desk} page={page} />
          </button>
          <Pin desk={desk} page={page} done={() => (others.length > 1 ? keys.ref.current?.focus() : close())} />
        </div>
      ))}
    </div>
  );
}
