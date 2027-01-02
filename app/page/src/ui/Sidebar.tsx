import { type CSSProperties, type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Desk, PROJECTS } from "../model/desk";
import { type Call, callOf } from "../model/calls";
import { withHint } from "../model/keys";
import type { Details } from "../model/manage";
import type { Place } from "../model/place";
import { lookOf } from "../model/pulls";
import { short } from "../model/seen";
import { CHATS, nameOf, type Group, type Item, type Mark, SHOWN, SHOWN_IN_ALL, isFiltered } from "../model/sidebar";
import { useStore } from "../model/store";
import { ago, told } from "../model/words";
import { GAP, edgesOf } from "./below";
import { CALLS, CallIcon } from "./CallIcon";
import { CreateFrom } from "./CreateFrom";
import { useHover } from "./HoverCard";
import { Icon, SpaceIcon, Ui } from "./icons";
import { Lights } from "./Lights";
import { isNaming, NameField } from "./NameField";
import { MenuItem, RowMenu } from "./RowMenu";
import { PullIcon } from "./PullParts";
import { measure, slide, unslide } from "./slide";
import { NewMenu } from "./NewMenu";
import { Foot, PagesMenu } from "./PagesMenu";
import { Coded } from "./Told";
import { ViewMenu } from "./ViewMenu";
import { SHOW_FILE } from "../model/system";

export const MARKS: Record<Mark, [icon: ReactNode, words: string]> = {
  needsYou: [<i className="dot" />, "Needs you"],
  working: [<Icon of="SPIN" />, "Working"],
  finished: [<Icon of="CHECK" />, "Finished"],
  failed: [<Icon of="CROSS" />, "Failed"],
  paused: [<Ui of="triangle-alert" size={14} color="var(--need)" />, "Paused"],
};
/** What a line of `--row` is higher by when it has a second line. */
const SECOND = 17;
/** What the card of a session that waits is high until it was measured, and the gap below it. */
const CARD = { height: 60, gap: 8 };
/** How many of these cards there are before a line counts the others, and what that line is known by. */
const CALLED = 3;
const CALLING = "calling";
/** Above the name of a section, and from there to its first row. */
const SECTION = { above: 16, name: 32 };

/** Two clicks that come this close after one another are a double one, as macOS has it unless somebody changed that, in milliseconds. */
const TWICE = 500;

const rowHeight = () => parseFloat(getComputedStyle(document.documentElement).getPropertyValue("--row"));
const at = (y: number, more?: CSSProperties): CSSProperties => ({
  position: "absolute", top: 0, transform: `translateY(${y}px)`, ...more,
});

type Menu = { x: number; y: number } & ({ group: Group } | { item: Item } | { from: string; above: number });

/** `Servo · main`, as far as the owner wants to see it. */
function whereOf(item: Item, view: Desk["view"]): string {
  return [view.repository && item.root !== CHATS && nameOf(item.root), view.branch && item.branch].filter(Boolean).join(" · ");
}

/** Where everything stands. Each part is placed by hand, so that it glides when the order changes. */
function layOut(desk: Desk, row: number, tall: Map<string, number>) {
  const { waiting, pinned, chats, groups, sections } = desk.lists;
  const groupOf = (item: Item) => (item.root === CHATS ? chats : groups.find((it) => it.root === item.root));
  const { view } = desk;
  /** What a search finds is never folded away. */
  const isOpenNow = (root: string) => desk.isSought || desk.isOpen(root);
  const heads: { name: string; y: number; icon?: "pin" | "folder"; opens?: boolean; folds?: boolean }[] = [];
  const rows: { item: Item; group: Group | undefined; y: number; h: number; isApart: boolean; isOff: boolean; where: string }[] = [];
  const cards: { item: Item; group: Group | undefined; y: number; h: number; where: string }[] = [];
  const spaces: { group: Group; y: number; isOpen: boolean; isOff: boolean }[] = [];
  const texts: { key: string; y: number; text: string; press?: () => void }[] = [];
  let y = 0;
  const put = (item: Item, group: Group | undefined, isApart: boolean, folded?: number) => {
    const where = whereOf(item, view);
    const h = row + (where ? SECOND : 0);
    rows.push({ item, group, y: folded ?? y, h, isApart, isOff: folded !== undefined, where });
    if (folded === undefined) y += h;
  };
  const head = (name: string, more: Partial<(typeof heads)[number]> = {}) => {
    if (y) y += SECTION.above;
    heads.push({ name, y, ...more });
    y += SECTION.name;
  };
  const apart = (items: Item[]) => {
    for (const item of items) put(item, groupOf(item), true);
  };
  /** The line that shows the rest of a list, or hides it again. */
  const rest = (key: string, more: number, shown: number, most: number) => {
    if (!more && !(desk.isWhole(key) && shown > most)) return;
    texts.push({ key: `${key} `, y, text: more ? `Show ${more} more` : "Show fewer", press: () => desk.toggleWhole(key) });
    y += row;
  };
  // What waits needs no heading: the cards say it.
  const calling = desk.isWhole(CALLING) ? waiting : waiting.slice(0, CALLED);
  for (const item of calling) {
    const h = tall.get(item.id) ?? CARD.height;
    cards.push({ item, group: groupOf(item), y, h, where: whereOf(item, view) });
    y += h + CARD.gap;
  }
  rest(CALLING, waiting.length - calling.length, calling.length, CALLED);
  if (pinned.length) {
    head("Pinned", { icon: "pin" });
    apart(pinned);
  }
  if (!chats.isOff) {
    const isOpen = isOpenNow(CHATS);
    if (y) y += SECTION.above;
    const top = y;
    spaces.push({ group: chats, y, isOpen, isOff: false });
    y += SECTION.name;
    for (const item of chats.items) put(item, chats, false, isOpen ? undefined : top);
    if (isOpen) rest(CHATS, chats.more, chats.items.length, SHOWN);
  }
  /** Whether a search finds something among the rest, or nothing at all. Only then there is a line for the rest. */
  const isFound = groups.some((it) => !it.isOff) || sections.length > 0;
  const hasRest = !desk.isSought || isFound || (!y && !rows.length);
  /** The button that arranges the rest stands on the line of its first heading. */
  const arranged = hasRest ? (y ? y + SECTION.above : 0) : null;
  const isHeaded = !desk.isSought || isFound;
  if (view.group === "workspace" && isHeaded) head("Projects", { icon: "folder", opens: true, folds: groups.some((it) => !it.isOff) });
  if (view.group === "none" && isHeaded) head("Sessions", { opens: true });
  for (const it of sections) {
    if (it.name) head(it.name);
    apart(it.items);
    rest(it.id, it.more, it.items.length, SHOWN_IN_ALL);
  }
  const isEmpty = desk.isSought ? hasRest && !isFound : view.group === "workspace" ? groups.length > 0 && groups.every((it) => it.isOff) : !sections.length && !pinned.length && !chats.items.length;
  if (isEmpty) {
    // Without a heading the button has this line.
    if (view.group === "status" || !isHeaded) y = arranged ?? y;
    texts.push({ key: "none", y, text: isFiltered(view) || desk.isSought ? "No session matches" : "No sessions yet" });
    y += row;
  }
  const isFolded = !isOpenNow(PROJECTS);
  for (const group of view.group === "workspace" ? groups.filter((it) => !it.isOff) : []) {
    const isOpen = isOpenNow(group.root);
    if (isFolded) {
      // They go up into their heading.
      const top = y - SECTION.name;
      spaces.push({ group, y: top, isOpen, isOff: true });
      for (const item of group.items) put(item, group, false, top);
      continue;
    }
    const top = y;
    spaces.push({ group, y, isOpen, isOff: false });
    y += row;
    for (const item of group.items) put(item, group, false, isOpen ? undefined : top);
    if (isOpen) rest(group.root, group.more, group.items.length, SHOWN);
  }
  return { heads, rows, cards, spaces, texts, arranged, height: y };
}

/** The sessions as they stand in the list, from top to bottom. */
const inOrder = ({ cards, rows }: Pick<ReturnType<typeof layOut>, "cards" | "rows">) => [...cards, ...rows.filter((it) => !it.isOff)].sort((a, b) => a.y - b.y).map((it) => it.item);
/** Open the session that is `by` below the one in view, also while the sidebar is hidden. */
export function stepSession(place: Place, by: 1 | -1) {
  const all = inOrder(layOut(place.desk, 1, new Map()));
  const now = all.findIndex((it) => it.id === place.conversation?.session);
  // From one that is not in the list, such as a new one, it begins at an end.
  const next = now < 0 ? all.at(by > 0 ? 0 : -1) : all[now + by];
  if (next) place.open(next.id);
}

export function Sidebar({ desk, place, hide }: {
  desk: Desk; place: Place; hide: () => void;
}) {
  useStore(desk);
  useStore(place);
  const manage = useStore(desk.manage);
  const { view } = desk;
  const [menu, setMenu] = useState<Menu | "view" | "new" | "pages" | null>(null);
  const plus = useRef<HTMLButtonElement>(null);
  const filter = useRef<HTMLButtonElement>(null);
  const [row] = useState(rowHeight);
  const list = useRef<HTMLDivElement>(null);
  const [, tick] = useState(0);
  useEffect(() => {
    // The times under the pointer go on.
    const timer = setInterval(() => tick((n) => n + 1), 60_000);
    return () => clearInterval(timer);
  }, []);
  // The pull requests of what is shown change on GitHub, and nobody says so.
  useEffect(() => {
    const look = () => !document.hidden && desk.readPulls();
    const timer = setInterval(look, 60_000);
    return () => clearInterval(timer);
  }, [desk]);

  const [tall, setTall] = useState(new Map<string, number>());
  const grew = (id: string, height: number) => setTall((all) => (all.get(id) === height ? all : new Map(all).set(id, height)));

  const { heads, rows, cards, spaces, texts, arranged, height } = layOut(desk, row, tall);
  const isShown = desk.isSought || desk.isOpen(PROJECTS);
  const now = place.conversation;
  const chosen = rows.find((it) => it.item.id === now?.session);
  const hover = useHover();
  const closeMenu = () => setMenu(null);
  // The menu of a project opens with the first click, and what closes it then lies over the button. So the second click of two lands on that.
  const pressed = useRef<{ at: number; root: string; edges: ReturnType<typeof edgesOf> } | null>(null);
  const closeOrBegin = ({ clientX: x, clientY: y }: React.MouseEvent) => {
    closeMenu();
    const it = pressed.current;
    pressed.current = null;
    if (!it || performance.now() - it.at > TWICE) return;
    const { left, right, top, bottom } = it.edges;
    if (x >= left && x <= right && y >= top && y <= bottom) place.new(it.root);
  };
  const pill = chosen && !chosen.isOff ? chosen : null;
  const last = useRef({ y: 0, h: row });
  if (pill) last.current = pill;

  const seen = inOrder({ cards, rows });
  const move = (event: React.KeyboardEvent) => {
    if ((event.target as Element).matches("input")) return;
    const own = (event.target as Element).closest<HTMLElement>("[data-id]")?.dataset.id;
    // Return opens a row that is not in view, as a click does, and renames the one that is.
    const does = event.key === "Enter" && own ? () => {
        if (own === now?.session) return handles(desk.item(own)!).beginName();
        hover.hide();
        place.open(own);
        requestAnimationFrame(() => place.toField());
      }
      : event.key === "Backspace" && (event.metaKey || event.ctrlKey) && own ? () => { hover.hide(); place.archives(own); }
      : null;
    if (does) {
      event.preventDefault();
      return does();
    }
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!by || !seen.length) return;
    event.preventDefault();
    const next = seen[Math.min(Math.max(seen.findIndex((it) => it.id === now?.session) + by, 0), seen.length - 1)]!;
    place.open(next.id);
    list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(next.id)}"]`)?.focus();
  };

  const handles = ({ id }: Item): Handles => ({
    open: () => { hover.hide(); place.open(id); },
    openMenu: (x, top) => { hover.hide(); setMenu({ item: desk.item(id)!, x, y: top }); },
    over: (row) => hover.over(id, row), out: hover.out, hide: hover.hide,
    beginName: () => { hover.hide(); manage.rename(id); },
    rename: manage.renames?.id === id && manage.renames.at === "sidebar" ? (name) => {
      const isByKey = isNaming();
      void manage.renamed(id, name);
      if (isByKey) requestAnimationFrame(() => place.toField());
    } : null,
  });

  return (
    <>
    <nav
      className="side1" aria-label="Sessions"
      style={{
        position: "absolute", top: 8, bottom: 8, left: 8, width: "calc(var(--sw) - 8px)", boxSizing: "border-box",
        borderRadius: "var(--corner)", padding: "0 8px 12px", display: "flex", flexDirection: "column", gap: 14,
      }}
    >
      <div className="strip" data-tauri-drag-region style={{ display: "flex", alignItems: "center", height: "calc(var(--strip) - 16px)", marginBottom: -8, flex: "none", padding: "0 0 0 10px" }}>
        <Lights margin={12} />
        <button type="button" className="ib" aria-label="Hide the sidebar" title="Hide the sidebar" onClick={hide}>
          <Icon of="SIDE" />
        </button>
        <span style={{ flex: 1 }} data-tauri-drag-region />
        <button
          ref={plus} type="button" className={`ib nnew ${menu === "new" ? "on" : ""}`} aria-label="New" title="New session or project"
          aria-haspopup="menu" aria-expanded={menu === "new"} onClick={() => { hover.hide(); setMenu(menu === "new" ? null : "new"); }}
        >
          <Icon of="PLUS" />
        </button>
      </div>
      <Find desk={desk} leave={() => place.toField()} into={() => list.current?.querySelector<HTMLElement>(`[data-id="${CSS.escape(seen[0]?.id ?? "")}"]`)?.focus()} open={() => seen[0] && place.open(seen[0].id)} />
      <div style={{ position: "relative", flex: 1, minHeight: 0 }}>
        <div
          ref={list} className="scroll" onKeyDown={move}
          onMouseEnter={() => desk.holdOrder(true)} onMouseLeave={() => desk.holdOrder(false)} onScroll={hover.hide}
          style={{ position: "absolute", inset: 0, overflowX: "hidden", overflowY: "auto" }}
        >
          <div style={{ height }} />
          <div
            className={`glide pill ${pill ? "" : "off"}`} aria-hidden
            style={at(last.current.y, { left: 0, right: 0, borderRadius: 10, height: last.current.h })}
          />
          {arranged !== null && <button
            ref={filter} type="button" className={`glide ib sm ${menu === "view" || isFiltered(view) ? "on" : ""}`} aria-label="Group, sort and filter"
            aria-expanded={menu === "view"} title={isFiltered(view) ? "Group, sort and filter. A filter is on" : "Group, sort and filter"}
            onClick={() => {
              hover.hide();
              setMenu(menu === "view" ? null : "view");
            }}
            style={at(arranged + 3, { right: 1, zIndex: 2 })}
          >
            <Icon of="FILTER" />
          </button>}
          {heads.map((it) => (
            <h3 key={it.name} className={`glide sech ${it.folds ? "folds" : ""} ${it.folds && !isShown ? "shut" : ""}`} style={at(it.y)}>
              {it.folds ? (
                <button type="button" className="sfo" aria-expanded={isShown} aria-label="Show the projects" disabled={desk.isSought} onClick={() => { hover.hide(); desk.toggleOpen(PROJECTS); }}>
                  <Swap isOpen={isShown}><Ui of={it.icon!} size={14} stroke={1.6} /></Swap>
                </button>
              ) : it.icon && <span className="sic"><Ui of={it.icon} size={14} stroke={1.6} /></span>}
              {it.opens ? (
                <button type="button" className="hgo" title={withHint("See all sessions", "sessions")} onClick={() => place.openAll()}>{it.name}{!it.folds && <Icon of="CHEV" />}</button>
              ) : it.name}
            </h3>
          ))}
          {spaces.map(({ group, y, isOpen, isOff }) => group.root === CHATS ? (
            <Chats key={CHATS} {...{ y, isOpen, desk, place }} isChosen={place.hall?.root === CHATS} />
          ) : (
            <Space
              key={group.root} {...{ group, y, isOpen, isOff, desk, place }}
              isChosen={place.hall?.root === group.root}
              openMenu={(x, top) => { hover.hide(); setMenu({ group, x, y: top }); }}
              createFrom={(button) => {
                hover.hide();
                const edges = edgesOf(button);
                setMenu({ from: group.root, x: edges.left, y: edges.bottom + GAP, above: edges.top - GAP });
                pressed.current = { at: performance.now(), root: group.root, edges };
              }}
              isFrom={typeof menu === "object" && !!menu && "from" in menu && menu.from === group.root}
            />
          ))}
          {texts.map((it) => {
            const style = at(it.y, {
              left: 32, height: row, display: "flex", alignItems: "center", whiteSpace: "nowrap",
              color: "var(--dim)",
            });
            return it.press ? (
              <button key={it.key} type="button" className="glide" style={style} onClick={it.press}>{it.text}</button>
            ) : (
              <span key={it.key} className="glide" style={style}>{it.text}</span>
            );
          })}
          {[...cards].sort((a, b) => (a.item.id < b.item.id ? -1 : 1)).map((it) => (
            <Waiting key={it.item.id} {...it} {...handles(it.item)} desk={desk} place={place} isChosen={it.item.id === now?.session} grew={grew} />
          ))}
          {[...rows].sort((a, b) => (a.item.id < b.item.id ? -1 : 1)).map((it) => (
            <Session key={it.item.id} desk={desk} {...it} {...handles(it.item)} isChosen={it === chosen} showsTime={view.time} />
          ))}
          {desk.problem && (
            <div className="notice" style={{ position: "absolute", top: height + 8, left: 0, right: 0 }}>
              <span>{told(desk.problem)}</span>
            </div>
          )}
        </div>
      </div>
      <div className="at-foot">
        {manage.toast && (
          <div key={manage.toast.text} className="toast in" role="status">
            <span className="cut" style={{ flex: 1 }} title={manage.toast.text}><Coded text={manage.toast.text} /></span>
            {manage.toast.act && <button type="button" className="tx tink" onClick={manage.toast.act.does}>{manage.toast.act.name}</button>}
          </div>
        )}
        <Foot desk={desk} place={place} isOpen={menu === "pages"} open={() => { hover.hide(); setMenu("pages"); }} />
      </div>
    </nav>
    {menu && <button type="button" className="veil" aria-label="Close" onClick={closeOrBegin} onContextMenu={(e) => { e.preventDefault(); closeMenu(); }} />}
    <NewMenu place={place} isOpen={menu === "new"} close={closeMenu} button={() => plus.current} side="right" />
    <PagesMenu desk={desk} place={place} isOpen={menu === "pages"} close={closeMenu} />
    <ViewMenu desk={desk} isOpen={menu === "view"} button={() => filter.current} close={closeMenu} />
    {menu && typeof menu !== "string" && ("item" in menu
      ? <RowMenu desk={desk} place={place} item={menu.item} x={menu.x} y={menu.y} at="sidebar" close={closeMenu} />
      : "from" in menu ? <CreateFrom key={menu.from} root={menu.from} x={menu.x} y={menu.y} above={menu.above} close={closeMenu} desk={desk} place={place} />
      : <SpaceMenu menu={menu} close={closeMenu} desk={desk} place={place} />)}
    {hover.card(desk)}
    </>
  );
}

/** The field that leaves only the sessions and projects that fit. What was said, files and commands are found with `⌘K`. */
function Find({ desk, leave, into, open }: { desk: Desk; leave: () => void; into: () => void; open: () => void }) {
  const field = useRef<HTMLInputElement>(null);
  const clear = () => {
    desk.seek("");
    field.current?.focus();
  };
  const press = (event: React.KeyboardEvent) => {
    if (event.nativeEvent.isComposing) return;
    if (event.key === "Escape") desk.sought ? clear() : leave();
    else if (event.key === "ArrowDown") into();
    else if (event.key === "Enter") desk.isSought && open();
    else return;
    event.preventDefault();
  };
  return (
    <label className="nfind">
      <Icon of="FINDS" />
      <input
        ref={field} type="text" data-find aria-label="Search the sidebar" placeholder="Search" title={withHint("Finds sessions and projects by name. Search everything:", "search")}
        spellCheck={false} autoComplete="off" autoCorrect="off" value={desk.sought} onChange={(event) => desk.seek(event.target.value)} onKeyDown={press}
      />
      {desk.sought && <button type="button" className="ib xs" aria-label="Clear the search" title="Clear" onClick={clear}><Icon of="X" /></button>}
    </label>
  );
}

/** An icon that gives way to a chevron under the pointer, where it folds what is below. */
const Swap = ({ isOpen, children }: { isOpen: boolean; children: ReactNode }) => (
  <span className="swap">
    <span className="a">{children}</span>
    <span className="b"><span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span></span>
  </span>
);

function Space({ group, y, isOpen, isOff, isChosen, desk, place, openMenu, createFrom, isFrom }: {
  createFrom: (button: Element) => void; isFrom: boolean; group: Group; y: number; isOpen: boolean; isOff: boolean; isChosen: boolean; desk: Desk; place: Place;
  openMenu: (x: number, y: number) => void;
}) {
  const { root, name, isMissing, waiting } = group;
  const toggle = () => desk.toggleOpen(root);
  const [renames, setRenames] = useState(false);
  /** Whether the click before this one opened its page, which a double click is not for. */
  const opened = useRef(false);
  return (
    <div
      className={`glide wsh ${isOff ? "off" : ""} ${isMissing ? "gone" : ""} ${isChosen ? "sel" : ""}`} style={at(y, { left: 0, right: 0 })}
      title={isMissing ? `${root} is not there any more` : short(root)}
      onContextMenu={(event) => {
        event.preventDefault();
        openMenu(event.clientX, event.clientY);
      }}
    >
      <button type="button" className="wfo" aria-expanded={isOpen} aria-label={`Show the sessions of ${name}`} disabled={desk.isSought} onClick={toggle}>
        <Swap isOpen={isOpen}><SpaceIcon icon={group.icon} color={group.color} /></Swap>
      </button>
      {renames ? (
        <NameField
          name={name} label="Name of the project" allowsNone
          done={(next) => {
            setRenames(false);
            if (next !== null && next !== name) desk.dress(root, { name: next }).catch((error: unknown) => desk.manage.fails(error));
          }}
        />
      ) : (
        <button
          type="button" className="wsn" aria-current={isChosen ? "page" : undefined} title="Open its sessions. Double-click to rename"
          onClick={({ detail }) => {
            if (detail > 1) return;
            opened.current = place.hall?.root !== root;
            place.openAll(root);
          }}
          onDoubleClick={() => {
            if (opened.current && place.hall?.root === root) place.move(-1);
            setRenames(true);
          }}
        >
          <span className="cut">{name}</span>
          {waiting > 0 && <span className="wnote">{waiting} {waiting === 1 ? "needs" : "need"} you</span>}
        </button>
      )}
      {!isMissing && !renames && (
        <span className="acts" style={isFrom ? { opacity: 1 } : {}}>
          <button
            type="button" className="ib sm" data-tip="Project settings" aria-label={`Settings for ${name}`}
            onClick={() => desk.host.openSettings(`workspace/${root}`)}
          >
            <Icon of="WSET" />
          </button>
          <button
            type="button" className={`ib sm ${isFrom ? "on" : ""}`} data-tip="New session" aria-label={`New session in ${name}`} aria-haspopup="menu" aria-expanded={isFrom}
            onClick={(event) => createFrom(event.currentTarget)}
          >
            <Icon of="PLUS" />
          </button>
        </span>
      )}
    </div>
  );
}

/** The heading of the chats. It folds and begins one like that of a project, but there is nothing to set. */
const Chats = ({ y, isOpen, isChosen, desk, place }: { y: number; isOpen: boolean; isChosen: boolean; desk: Desk; place: Place }) => (
  <div className={`glide wsh chh ${isChosen ? "sel" : ""}`} style={at(y, { left: 0, right: 0 })}>
    <button type="button" className="wfo" aria-expanded={isOpen} aria-label="Show the chats" disabled={desk.isSought} onClick={() => desk.toggleOpen(CHATS)}>
      <Swap isOpen={isOpen}><Ui of="message-circle" size={14} /></Swap>
    </button>
    <button type="button" className="wsn" aria-current={isChosen ? "page" : undefined} title="See all chats" onClick={() => place.openAll(CHATS)}>Chats</button>
    <span className="acts">
      <button type="button" className="ib sm" data-tip="New chat" aria-label="New chat" onClick={() => place.new(CHATS)}><Icon of="PLUS" /></button>
    </span>
  </div>
);

/** What can be done with a session in the list, however it is drawn. */
interface Handles {
  open: () => void;
  openMenu: (x: number, y: number) => void;
  over: (row: Element) => void;
  out: () => void;
  hide: () => void;
  beginName: () => void;
  rename: ((name: string | null) => void) | null;
}

/** A session that calls the owner, led by what it needs from them. What is short is answered here, and anything else in the session. */
function Waiting({ item, group, y, where, desk, place, isChosen, grew, open, openMenu, over, out, hide, beginName, rename }: Handles & {
  item: Item; group: Group | undefined; y: number; where: string; desk: Desk; place: Place; isChosen: boolean; grew: (id: string, height: number) => void;
}) {
  const own = useRef<HTMLDivElement>(null);
  const { manage } = desk;
  const { id } = item;
  /** The question that was answered here, by its place in the session. */
  const [answered, setAnswered] = useState<number | null>(null);
  // One that was answered stays in view until Servo says what is next. Under the pointer nothing else changes, as its
  // buttons and the rows below would move.
  const kept = useRef<Details | null>(null);
  const next = manage.known(id);
  const [was, is] = [kept.current?.ask?.order, next?.ask?.order];
  const isAnswered = was !== undefined && was === answered;
  if (next && (isAnswered ? is !== undefined : !desk.isHeld || was === is)) kept.current = next;
  const details = kept.current;
  const ask = details?.ask ?? null;
  /** Nothing is written until it is known what it asks, so that it doesn't change right away. */
  const isKnown = !!details || desk.isHeld;
  const waits = item.mark === "needsYou" || item.mark === "failed" || item.mark === "paused";
  const isStopped = waits && item.mark !== "needsYou";
  // One that is over stays as it looked.
  const shown = useRef<Call | null>(null);
  if (waits || !shown.current) shown.current = callOf(item, details, desk.row(id)?.running?.event?.line);
  const call = shown.current;
  const { kind, brief } = call;
  // While the pointer is over the list, one that was answered stays as high as it was.
  const last = useRef(0);
  useEffect(() => void (waits && manage.about(id)), [id, waits, manage.version, desk.version]);
  useLayoutEffect(() => {
    const it = own.current;
    if (!it) return;
    const say = () => {
      last.current = it.offsetHeight;
      grew(id, it.offsetHeight);
    };
    say();
    const sizes = new ResizeObserver(say);
    sizes.observe(it);
    return () => sizes.disconnect();
  }, [id]);
  const answer = (choice: { answer: Parameters<typeof manage.answer>[1]["answer"] }) => async (event: React.MouseEvent) => {
    // The second press of a double click is for nothing.
    if (event.detail > 1 || !ask) return;
    setAnswered(ask.order);
    if (!(await manage.answer(id, choice))) setAnswered(null);
  };
  const [isTrying, setTrying] = useState(false);
  const retry = async (event: React.MouseEvent) => {
    if (event.detail > 1) return;
    setTrying(true);
    await manage.retry(id);
    setTrying(false);
  };
  const go = () => {
    open();
    if (call.does === "pull") place.toTab("Pull requests");
  };
  // Room is kept for buttons until it is known whether there are some.
  const hasButtons = !!brief || call.does === "retry" || (!isKnown && (kind === "question" || kind === "error"));
  return (
    <div
      ref={own} className={`glide needs is-${kind} ${isChosen ? "on" : ""}`} role="group" aria-label={`${CALLS[kind][1]}: ${item.name}`}
      style={at(y, { left: 0, right: 0, minHeight: waits ? undefined : last.current })}
      onMouseLeave={out}
      onContextMenu={(event) => {
        event.preventDefault();
        openMenu(event.clientX, event.clientY);
      }}
    >
      <span className="wh"><CallIcon of={kind} /></span>
      {rename ? (
        <div className="nmf"><NameField name={item.name} label="Name of the session" done={rename} /></div>
      ) : (
        <button
          type="button" className="nm cut" data-id={id} aria-current={isChosen} onClick={go} onDoubleClick={beginName} onBlur={out}
          onMouseEnter={() => over(own.current!)}
          onFocus={(event) => event.currentTarget.matches(":focus-visible") && over(own.current!)}
          onKeyDown={(event) => event.key === "Escape" && hide()}
          aria-label={[item.name, group && `in ${group.name}`, waits && MARKS[item.mark!][1]].filter(Boolean).join(", ")}
        >
          {item.name}
        </button>
      )}
      {isStopped && !rename && <button type="button" className="ib sm away" aria-label={`Put away ${item.name}`} title="Put away" onClick={() => { hide(); desk.putAway(id); }}><Icon of="X" /></button>}
      {where && <span className="cut wr">{where}</span>}
      {!waits ? <p className="cut" style={{ color: "var(--dim)" }}>{item.mark ? MARKS[item.mark][1] : "Answered"}</p> : (
        <>
          <div className="asks">
            <p className={brief ? "" : "clamp"} style={isKnown ? {} : { visibility: "hidden" }}>{call.title}</p>
            {!hasButtons && <Icon of="CHEV" />}
          </div>
          {hasButtons && (
            <div className="as">
              {brief ? brief.choices.map((it, n) => (
                <button key={n} type="button" className="ch" disabled={ask!.order === answered} onClick={answer(it)}>{it.name}</button>
              )) : isKnown && <button type="button" className="ch" disabled={isTrying} onClick={retry}>Try again</button>}
            </div>
          )}
        </>
      )}
    </div>
  );
}

function Session({ desk, item, group, y, h, where, isApart, isOff, isChosen, showsTime, open, openMenu, over, out, hide, beginName, rename }: Handles & {
  item: Item; group: Group | undefined; y: number; h: number; where: string; desk: Desk; isApart: boolean; isOff: boolean; isChosen: boolean; showsTime: boolean;
}) {
  const title = useRef<HTMLSpanElement>(null);
  // The one in view has its message in the field.
  const hasDraft = !isChosen && !!desk.draftOf(item.id).trim();
  useLayoutEffect(() => {
    if (title.current) measure(title.current);
  }, [item.name, item.mark, showsTime, hasDraft]);
  // The time comes in and leaves less room for the name.
  const glide = () => {
    if (title.current) measure(title.current);
    slide(title.current);
  };
  const enter = (event: React.SyntheticEvent) => {
    glide();
    over(event.currentTarget);
  };
  const leave = () => {
    unslide(title.current);
    if (title.current) measure(title.current);
    out();
  };
  if (rename)
    return (
      <div className={`glide rw ${isOff ? "off" : ""}`} style={at(y, { left: 0, right: 0, height: h, display: "flex", padding: "3px 4px 0 25px", boxSizing: "border-box" })}>
        <NameField name={item.name} label="Name of the session" done={rename} />
      </div>
    );
  return (
    <div
      className={`glide rw ${isOff ? "off" : ""}`} onMouseEnter={enter} onMouseLeave={leave}
      style={at(y, { left: 0, right: 0, height: h })}
    >
      <button
        type="button" className="row" data-id={item.id} aria-current={isChosen} onClick={open} onDoubleClick={beginName} onBlur={leave}
        // Only the keyboard asks for the card this way. A click opens the session.
        onFocus={(event) => (event.currentTarget.matches(":focus-visible") ? enter(event) : glide())}
        onKeyDown={(event) => event.key === "Escape" && hide()}
        onContextMenu={(event) => {
          event.preventDefault();
          openMenu(event.clientX, event.clientY);
        }}
        aria-label={[item.name, isApart && group && `in ${group.name}`, item.mark && MARKS[item.mark][1], hasDraft && "Unsent message", item.pull && `Pull request ${item.pull.number}, ${lookOf(item.pull.state, item.pull.isMerging).name}`].filter(Boolean).join(", ")}
        style={{
          width: "100%", height: "100%", boxSizing: "border-box", borderRadius: 10, padding: "calc((var(--row) - 18px) / 2) 9px 0 32px",
          display: "flex", gap: 8, alignItems: "flex-start",
        }}
      >
        <span style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column", gap: 1 }}>
          <span ref={title} className="ttl" style={{ lineHeight: "18px", color: item.isArchived ? "var(--dim)" : "var(--ink)" }}>
            <span><span>{item.name}</span><span aria-hidden>{item.name}</span></span>
          </span>
          {where && <span className="cut" style={{ fontSize: 12, lineHeight: "16px", color: "var(--dim)" }}>{where}</span>}
        </span>
        <span className={`tm ${showsTime ? "on" : ""}`}>{ago(item.used)}</span>
        {hasDraft && <span className="st" title="Has a message that was not sent"><Ui of="pencil" size={13} stroke={1.5} color="var(--dim)" /></span>}
        {item.pull && <span className="st"><PullIcon of={item.pull} isMerging={item.pull.isMerging} /></span>}
        {item.mark && <span className="st">{MARKS[item.mark][0]}</span>}
      </button>
    </div>
  );
}

function SpaceMenu({ menu, close, desk, place }: {
  menu: { group: Group; x: number; y: number }; close: () => void; desk: Desk; place: Place;
}) {
  const { root, name, isMissing } = menu.group;
  const act = (what: string, icon: React.ComponentProps<typeof MenuItem>["icon"], does: () => void) => (
    <MenuItem name={what} icon={icon} pick={() => { close(); does(); }} />
  );
  return (
    <div
      className="glass pop tl2 on" role="menu" aria-label={name}
      style={{ position: "absolute", left: menu.x, top: Math.min(menu.y, innerHeight - 170), width: 196, boxSizing: "border-box", borderRadius: 16, padding: 6 }}
    >
      {!isMissing && act("New Session", "plus", () => place.new(root))}
      {!isMissing && act("Project Settings…", "settings", () => desk.host.openSettings(`workspace/${root}`))}
      {!isMissing && !desk.host.isAway && act(SHOW_FILE, "folder", () => desk.host.reveal(root))}
      {!isMissing && <div className="sepl" />}
      {act("Remove from Sidebar", "panel-left", () => desk.remove(root))}
    </div>
  );
}
