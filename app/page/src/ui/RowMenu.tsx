import { useEffect, useRef } from "react";
import type { Desk } from "../model/desk";
import type { Place } from "../model/place";
import type { Item } from "../model/sidebar";
import type icons from "../design/ui.json";
import { Ui } from "./icons";

export const MenuItem = ({ name, icon, keys, pick }: { name: string; icon: keyof typeof icons; keys?: string; pick: () => void }) => (
  <button type="button" className="opt" role="menuitem" onClick={pick}>
    <Ui of={icon} size={15} stroke={1.4} color="var(--dim)" />
    <span style={{ flex: 1, textAlign: "left" }}>{name}</span>
    {keys && <span className="v" aria-hidden>{keys}</span>}
  </button>
);

/** `↑` and `↓` go through the buttons of a menu, which has the keyboard while it is open. */
export function useMenuKeys<Box extends HTMLElement>(isOpen: boolean) {
  const own = useRef<Box>(null);
  useEffect(() => {
    if (!isOpen) return;
    const before = document.activeElement as HTMLElement | null;
    own.current?.focus({ preventScroll: true });
    return () => {
      if (own.current?.contains(document.activeElement) || document.activeElement === document.body) before?.focus?.({ preventScroll: true });
    };
  }, [isOpen]);
  const onKeyDown = (event: React.KeyboardEvent) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!by) return;
    event.preventDefault();
    event.stopPropagation();
    const all = [...own.current!.querySelectorAll("button")];
    const at = all.indexOf(document.activeElement as HTMLButtonElement);
    all[at < 0 ? (by > 0 ? 0 : all.length - 1) : (at + by + all.length) % all.length]?.focus();
  };
  return { ref: own, onKeyDown, tabIndex: -1 };
}

/** What can be done with a session, for the menu that is around it. */
export function SessionItems({ desk, place, item, close, rename, isHere = false }: {
  desk: Desk; place: Place; item: Item; close: () => void; rename: () => void;
  /** Whether it is the session in view, which has its pull request and its inspector beside this. */
  isHere?: boolean;
}) {
  const { manage } = desk;
  const { id } = item;
  const canGo = manage.canGo(item);
  const act = (name: string, icon: keyof typeof icons, does: () => void) => (
    <MenuItem name={name} icon={icon} pick={() => { close(); does(); }} />
  );
  return (
    <>
      {act(item.isPinned ? "Unpin" : "Pin", item.isPinned ? "pin-off" : "pin", () => void manage.pin(id))}
      {act("Rename", "pencil", rename)}
      {!(isHere && place.inspector) && act("Inspect", "list-tree", () => place.inspectSession(id))}
      {!canGo && act("Stop", "circle-stop", () => manage.stop([id]))}
      {item.state === "finished" && act("Mark as read", "check-check", () => manage.read(id))}
      {act("Copy session ID", "copy", () => manage.copyId(id))}
      {act("Export…", "share", () => manage.export([id]))}
      {!isHere && item.pull && act(`Open pull request ${item.pull.number}`, "git-pull-request", () => desk.host.openLink(item.pull!.url))}
      {canGo && (
        <>
          <div className="sepl" />
          {item.isArchived ? act("Unarchive", "archive", () => void manage.unarchive([id])) : act("Archive", "archive", () => void manage.archive([id]))}
          {act("Delete…", "trash", () => manage.delete([id]))}
        </>
      )}
    </>
  );
}

/** What can be done with a session, over its row in the sidebar or on the page with all of them. */
export function RowMenu({ desk, place, item, x, y, at, close }: {
  desk: Desk; place: Place; item: Item; x: number; y: number; at: "sidebar" | "all"; close: () => void;
}) {
  const keys = useMenuKeys<HTMLDivElement>(true);
  return (
    <div
      {...keys} className="glass pop tl2 on" role="menu" aria-label={item.name}
      style={{ position: "absolute", left: x, top: `max(8px,min(${y}px,calc(100% - 310px)))`, width: 206, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5, outline: "none" }}
    >
      <SessionItems {...{ desk, place, item, close }} rename={() => desk.manage.rename(item.id, at)} />
    </div>
  );
}
