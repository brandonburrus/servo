import { type CSSProperties, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Desk } from "../model/desk";
import type { Place } from "../model/place";
import { short } from "../model/seen";
import type { Group, Item, Mark } from "../model/sidebar";
import { useStore } from "../model/store";
import { ago } from "../model/words";
import type icons from "../design/ui.json";
import { Icon, SpaceIcon, Ui } from "./icons";
import { measure, slide, unslide } from "./slide";

const MARKS: Record<Mark, [icon: ReactNode, words: string]> = {
  needsYou: [<i className="dot" />, "Needs you"],
  working: [<Icon of="SPIN" />, "Working"],
  finished: [<Icon of="CHECK" />, "Finished"],
  failed: [<Icon of="CROSS" />, "Failed"],
};
/** What a line of `--row` is higher by when it has a second line. */
const SECOND = 17;

const rowHeight = () => parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--row"));
const at = (y: number, more?: CSSProperties): CSSProperties => ({
  position: "absolute", top: 0, transform: `translateY(${y}px)`, ...more,
});

interface Menu {
  group: Group;
  x: number;
  y: number;
}

/** Where everything stands. Each part is placed by hand, so that it glides when the order changes. */
function layOut(desk: Desk, row: number) {
  const { waiting, groups } = desk.lists;
  const heads: { name: string; y: number }[] = [];
  const rows: { item: Item; group: Group | undefined; y: number; h: number; isApart: boolean; isOff: boolean }[] = [];
  const spaces: { group: Group; y: number; isOpen: boolean }[] = [];
  const texts: { key: string; y: number; text: string; press?: () => void }[] = [];
  const high = (it: Item) => row + (it.mark === "needsYou" && it.line ? SECOND : 0);
  let y = 0;
  if (waiting.length) {
    heads.push({ name: "Needs you", y });
    y += 26;
    for (const item of waiting) {
      const group = groups.find((it) => it.root === item.root);
      rows.push({ item, group, y, h: high(item), isApart: true, isOff: false });
      y += high(item) + 1;
    }
    y += 12;
  }
  heads.push({ name: "Sessions", y });
  y += 26;
  for (const group of groups) {
    const isOpen = desk.isOpen(group.root);
    const head = y;
    spaces.push({ group, y, isOpen });
    y += row + 1;
    for (const item of group.items) {
      rows.push({ item, group, y: isOpen ? y : head, h: high(item), isApart: false, isOff: !isOpen });
      if (isOpen) y += high(item) + 1;
    }
    if (isOpen && !group.items.length) {
      const n = group.waiting;
      const text = !n ? "No sessions yet" : n === 1 ? "1 needs you" : `${n} need you`;
      texts.push({ key: group.root, y: head + row, text });
      y += row + 1;
    }
    if (isOpen && (group.more || (desk.isWhole(group.root) && group.items.length > 10))) {
      const text = group.more ? `Show ${group.more} more` : "Show fewer";
      texts.push({ key: `${group.root} `, y, text, press: () => desk.toggleWhole(group.root) });
      y += row + 1;
    }
    y += 3;
  }
  return { heads, rows, spaces, texts, height: y };
}

export function Sidebar({ desk, place, hide }: { desk: Desk; place: Place; hide: () => void }) {
  useStore(desk);
  useStore(place);
  const [menu, setMenu] = useState<Menu | "view" | null>(null);
  const [row] = useState(rowHeight);
  const list = useRef<HTMLDivElement>(null);
  const [, tick] = useState(0);
  useEffect(() => {
    // The times under the pointer go on.
    const timer = setInterval(() => tick((n) => n + 1), 60_000);
    return () => clearInterval(timer);
  }, []);

  const { heads, rows, spaces, texts, height } = layOut(desk, row);
  const now = place.conversation;
  const chosen = rows.find((it) => it.item.id === now?.session);
  const pill = chosen && !chosen.isOff ? chosen : null;
  const last = useRef({ y: 0, h: row });
  if (pill) last.current = pill;

  const move = (event: React.KeyboardEvent) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const seen = rows.filter((it) => !it.isOff).sort((a, b) => a.y - b.y);
    if (!by || !seen.length) return;
    event.preventDefault();
    const next = seen[Math.min(Math.max(seen.findIndex((it) => it === chosen) + by, 0), seen.length - 1)]!;
    place.open(next.item.id);
    list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(next.item.id)}"]`)?.focus();
  };

  return (
    <nav
      className="glass" aria-label="Sessions"
      style={{
        position: "absolute", top: 8, bottom: 8, left: 8, width: 264, boxSizing: "border-box",
        borderRadius: 18, padding: "8px 8px 12px", display: "flex", flexDirection: "column", gap: 18,
      }}
    >
      <div data-tauri-drag-region style={{ display: "flex", alignItems: "center", height: "calc(var(--strip) - 32px)", flex: "none", padding: "0 2px 0 10px" }}>
        <Lights margin={12} />
        <button type="button" className="ib" aria-label="Hide the sidebar" title="Hide the sidebar" onClick={hide}>
          <Icon of="SIDE" />
        </button>
        <span style={{ flex: 1 }} data-tauri-drag-region />
        <button type="button" className="ib" aria-label="New session" title="New session  ⌘N" onClick={() => place.newHere()}>
          <Icon of="PLUS" />
        </button>
      </div>
      <div style={{ position: "relative", flex: 1, minHeight: 0 }}>
        <button
          type="button" className={`ib sm ${menu === "view" ? "on" : ""}`} aria-label="What the sidebar shows"
          aria-expanded={menu === "view"} title="What the sidebar shows"
          onClick={() => setMenu(menu === "view" ? null : "view")}
          style={{ position: "absolute", right: 4, top: -4, zIndex: 2 }}
        >
          <Icon of="FILTER" />
        </button>
        <div
          ref={list} className="scroll" onKeyDown={move}
          onMouseEnter={() => desk.holdOrder(true)} onMouseLeave={() => desk.holdOrder(false)}
          style={{ position: "absolute", inset: 0, overflowX: "hidden", overflowY: "auto" }}
        >
          <div style={{ height }} />
          <div
            className={`glide pill ${pill ? "" : "off"}`} aria-hidden
            style={at(last.current.y, { left: 0, right: 0, borderRadius: 9, height: last.current.h })}
          />
          {heads.map((it) => (
            <h3
              key={it.name} className="glide"
              style={at(it.y, { left: 10, margin: 0, fontSize: 12, fontWeight: 600, lineHeight: "18px", color: "var(--dim)" })}
            >
              {it.name}
            </h3>
          ))}
          {spaces.map(({ group, y, isOpen }) => (
            <Space
              key={group.root} {...{ group, y, isOpen, desk, place }}
              isAlert={!isOpen && group.waiting > 0}
              openMenu={(x, top) => setMenu({ group, x, y: top })}
            />
          ))}
          {texts.map((it) => {
            const style = at(it.y, {
              left: 35, height: row, display: "flex", alignItems: "center", whiteSpace: "nowrap",
              color: "var(--dim)",
            });
            return it.press ? (
              <button key={it.key} type="button" className="glide" style={style} onClick={it.press}>{it.text}</button>
            ) : (
              <span key={it.key} className="glide" style={style}>{it.text}</span>
            );
          })}
          {[...rows].sort((a, b) => (a.item.id < b.item.id ? -1 : 1)).map((it) => (
            <Session
              key={it.item.id} {...it} isChosen={it === chosen} open={() => place.open(it.item.id)}
            />
          ))}
          {desk.problem && (
            <div className="notice" style={{ position: "absolute", top: height + 8, left: 0, right: 0 }}>
              <span>{desk.problem.message}{desk.problem.hint ? `. ${desk.problem.hint}` : ""}</span>
            </div>
          )}
        </div>
      </div>
      <div style={{ display: "flex", alignItems: "center" }}>
        <button type="button" className="tx t13" style={{ gap: 8 }} title="Settings  ⌘," onClick={() => desk.host.openSettings()}>
          <Ui of="settings" stroke={1.4} />Settings
        </button>
      </div>
      {menu && <button type="button" className="veil" aria-label="Close" onClick={() => setMenu(null)} onContextMenu={(e) => { e.preventDefault(); setMenu(null); }} />}
      <div
        className={`glass pop tr ${menu === "view" ? "on" : ""}`} role="group" aria-label="What the sidebar shows"
        style={{ position: "absolute", top: 76, left: 34, width: 236, boxSizing: "border-box", borderRadius: 14, padding: 6 }}
      >
        <button
          type="button" className="opt" aria-pressed={desk.own.showsTerminal}
          onClick={() => { desk.toggleTerminal(); setMenu(null); }}
        >
          <Ui of="square-terminal" size={15} stroke={1.4} color="var(--dim)" />
          <span className="cut" style={{ flex: 1, textAlign: "left" }}>Terminal Sessions</span>
          {desk.own.showsTerminal && <Icon of="TICK" />}
        </button>
      </div>
      <SpaceMenu menu={menu === "view" ? null : menu} close={() => setMenu(null)} desk={desk} place={place} />
    </nav>
  );
}

/** The room of the window's own buttons, which macOS draws there, in one size at any zoom. In a browser they are drawn here. */
export const Lights = ({ margin }: { margin: number }) => (
  <span aria-hidden data-tauri-drag-region className="tls" style={{ marginRight: margin }}>
    {["#ff5f57", "#febc2e", "#28c840"].map((it) => (
      <i key={it} className="tl" style={{ background: "isTauri" in window ? "none" : it }} />
    ))}
  </span>
);

function Space({ group, y, isOpen, isAlert, desk, place, openMenu }: {
  group: Group; y: number; isOpen: boolean; isAlert: boolean; desk: Desk; place: Place;
  openMenu: (x: number, y: number) => void;
}) {
  const { root, name, isMissing } = group;
  const toggle = () => desk.toggleOpen(root);
  return (
    <div
      className={`glide wsh ${isMissing ? "gone" : ""}`} style={at(y, { left: 0, right: 0 })}
      title={isMissing ? `${root} is not there any more` : short(root)}
      onContextMenu={(event) => {
        event.preventDefault();
        openMenu(event.clientX, event.clientY);
      }}
    >
      <button type="button" className="wfo" aria-expanded={isOpen} aria-label={`Show the sessions of ${name}`} onClick={toggle}>
        <span className="swap">
          <span className="a"><SpaceIcon icon={group.icon} color={group.color} /></span>
          <span className="b"><span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span></span>
        </span>
      </button>
      <button type="button" className="wsn" onClick={toggle}>
        <span className="cut">{name}</span>
        {isAlert && <i className="dot" />}
      </button>
      {!isMissing && (
        <span className="acts">
          <button
            type="button" className="ib sm" data-tip="New session" aria-label={`New session in ${name}`}
            onClick={() => place.new(root)}
          >
            <Icon of="PLUS" />
          </button>
        </span>
      )}
    </div>
  );
}

function Session({ item, group, y, h, isApart, isOff, isChosen, open }: {
  item: Item; group: Group | undefined; y: number; h: number; isApart: boolean; isOff: boolean;
  isChosen: boolean; open: () => void;
}) {
  const title = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (title.current) measure(title.current);
  }, [item.name, item.mark]);
  const over = () => slide(title.current);
  const out = () => unslide(title.current);
  return (
    <div
      className={`glide rw ${isOff ? "off" : ""}`} onMouseEnter={over} onMouseLeave={out}
      style={at(y, { left: 0, right: 0, height: h })}
    >
      <button
        type="button" className="row" data-id={item.id} aria-current={isChosen} onClick={open} onFocus={over} onBlur={out}
        aria-label={[item.name, isApart && group && `in ${group.name}`, item.mark && MARKS[item.mark][1]].filter(Boolean).join(", ")}
        style={{
          width: "100%", height: "100%", boxSizing: "border-box", borderRadius: 9, padding: "calc((var(--row) - 18px) / 2) 10px",
          display: "flex", gap: 9, alignItems: "flex-start",
        }}
      >
        <span className="st" style={{ width: 16 }}>
          {isApart && <SpaceIcon icon={group?.icon ?? null} color={group?.color ?? null} size={15} />}
        </span>
        <span style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 1 }}>
          <span ref={title} className="ttl" style={{ lineHeight: "18px", color: "var(--ink)" }}>
            <span><span>{item.name}</span><span aria-hidden>{item.name}</span></span>
          </span>
          {item.mark === "needsYou" && item.line && (
            <span className="cut" style={{ fontSize: 12, lineHeight: "16px", color: "var(--need)" }}>{item.line}</span>
          )}
        </span>
        <span className="tm">{ago(item.used)}</span>
        {item.mark && <span className="st">{MARKS[item.mark][0]}</span>}
      </button>
    </div>
  );
}

function SpaceMenu({ menu, close, desk, place }: { menu: Menu | null; close: () => void; desk: Desk; place: Place }) {
  if (!menu) return null;
  const { root, isMissing } = menu.group;
  const act = (name: string, icon: keyof typeof icons, does: () => void) => (
    <button type="button" className="opt" onClick={() => { close(); does(); }}>
      <Ui of={icon} size={15} stroke={1.4} color="var(--dim)" />
      <span style={{ flex: 1, textAlign: "left" }}>{name}</span>
    </button>
  );
  return (
    <div
      className="glass pop tl2 on" role="group" aria-label={menu.group.name}
      style={{ position: "absolute", left: Math.min(menu.x - 8, 60), top: Math.min(menu.y - 8, innerHeight - 130), width: 196, boxSizing: "border-box", borderRadius: 14, padding: 6 }}
    >
      {!isMissing && act("New Session", "plus", () => place.new(root))}
      {!isMissing && act("Show in Finder", "folder", () => desk.host.reveal(root))}
      {!isMissing && <div className="sepl" />}
      {act("Remove from Sidebar", "panel-left", () => desk.remove(root))}
    </div>
  );
}
