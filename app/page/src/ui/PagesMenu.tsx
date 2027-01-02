import { type ReactNode, useEffect, useRef } from "react";
import guides from "../design/guides.json";
import type { Desk } from "../model/desk";
import type { Page, Place } from "../model/place";
import { FOOT, type FootPage } from "../model/sidebar";
import { useStore } from "../model/store";
import { Line, Ui } from "./icons";
import { useMenuKeys } from "./RowMenu";

const PAGES: Record<FootPage, { name: string; icon: (size?: number) => ReactNode }> = {
  automations: { name: "Automations", icon: (size) => <Ui of="alarm-clock" size={size ?? 16} stroke={1.4} /> },
  workflows: { name: "Workflows", icon: (size) => <Line d={guides.workflow} size={size ?? 16} stroke={1.4} /> },
  memory: { name: "Memory", icon: (size) => <Ui of="brain" size={size ?? 16} stroke={1.4} /> },
  reflection: { name: "Reflection", icon: (size) => <Ui of="sprout" size={size ?? 16} stroke={1.4} /> },
  usage: { name: "Usage", icon: (size) => <Ui of="chart-column" size={size ?? 16} stroke={1.4} /> },
  settings: { name: "Settings", icon: (size) => <Ui of="settings" size={size ?? 16} stroke={1.4} /> },
};
export const pageNamed = (is: Page["is"]) => PAGES[is].name;
export const pageIcon = (is: Page["is"]) => PAGES[is].icon();

const open = (desk: Desk, place: Place, page: FootPage) => (page === "settings" ? desk.host.openSettings() : place.toPage({ is: page }));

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

/** The bottom of the sidebar: a row for each page that the owner pinned, and the button for the menu with the others, across from the last one. */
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
      <button type="button" className={`tx t13 at-nav ${at === page ? "on" : ""}`} aria-current={at === page ? "page" : undefined} onClick={() => open(desk, place, page)}>
        {PAGES[page].icon()}<span style={{ flex: 1, textAlign: "left" }}>{PAGES[page].name}</span>
        <Count desk={desk} page={page} />
      </button>
      <Pin desk={desk} page={page} done={() => button.current?.focus()} />
    </div>
  );
  const last = pinned.at(-1);
  // What needs the owner is not hidden in a menu.
  const calls = others.includes("automations") ? needing : 0;
  return (
    <>
      {(others.length ? pinned.slice(0, -1) : pinned).map(row)}
      {others.length > 0 && (
        <div className="pgl">
          {last ? row(last) : <span style={{ flex: 1 }} />}
          <button
            ref={button} type="button" className={`ib rf-grid ${isOpen || others.some((it) => it === at) ? "on" : ""}`}
            aria-label={calls ? `More pages, ${calls} ${calls === 1 ? "automation needs" : "automations need"} you` : "More pages"} title={calls ? `${calls} ${calls === 1 ? "automation needs" : "automations need"} you` : others.map((it) => PAGES[it].name).join(", ")}
            aria-haspopup="menu" aria-expanded={isOpen} onPointerEnter={count} onFocus={count} onClick={openMenu}
          >
            <Ui of="ellipsis-vertical" />
            {calls > 0 && <i className="pgd" aria-hidden />}
          </button>
        </div>
      )}
    </>
  );
}

/** The pages that are not pinned, above the button at the bottom of the sidebar. */
export function PagesMenu({ desk, place, isOpen, close }: { desk: Desk; place: Place; isOpen: boolean; close: () => void }) {
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  const others = FOOT.filter((it) => !desk.isInFoot(it));
  /** `→` goes to the pin of a row and `←` back, and up and down only through the rows. */
  const press = (event: React.KeyboardEvent) => {
    const rows = [...keys.ref.current!.querySelectorAll<HTMLElement>(".pgr")];
    const n = rows.findIndex((it) => it.contains(document.activeElement));
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const to = by ? rows[n < 0 ? (by > 0 ? 0 : rows.length - 1) : (n + by + rows.length) % rows.length]?.querySelector<HTMLElement>(".opt")
      : event.key === "ArrowRight" ? rows[n]?.querySelector<HTMLElement>(".pgp") : event.key === "ArrowLeft" ? rows[n]?.querySelector<HTMLElement>(".opt") : null;
    if (!to) return;
    event.preventDefault();
    event.stopPropagation();
    to.focus();
  };
  return (
    <div ref={keys.ref} tabIndex={-1} onKeyDown={press} className={`glass pop rf-pages ${isOpen ? "on" : ""}`} role="menu" aria-label="Pages" inert={!isOpen} style={{ outline: "none" }}>
      {others.map((page) => (
        <div key={page} className="pgr" role="none">
          <button type="button" className="opt" role="menuitem" aria-current={place.page?.is === page ? "page" : undefined} onClick={() => { close(); open(desk, place, page); }}>
            <span style={{ display: "flex", color: "var(--dim)" }}>{PAGES[page].icon(15)}</span><span style={{ flex: 1, textAlign: "left" }}>{PAGES[page].name}</span>
            <Count desk={desk} page={page} />
          </button>
          <Pin desk={desk} page={page} done={() => (others.length > 1 ? keys.ref.current?.focus() : close())} />
        </div>
      ))}
    </div>
  );
}
