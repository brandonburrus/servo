import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Desk } from "../model/desk";
import { type From, STATES, type State, type View, isFiltered } from "../model/sidebar";
import type icons from "../design/ui.json";
import { useBelow } from "./below";
import { Icon, Ui } from "./icons";
import { STATES as PULLS } from "../model/pulls";
import { useMenuKeys } from "./RowMenu";

interface Pick {
  name: string;
  isOn: boolean;
  pick: () => void;
}
interface Sub {
  id: string;
  name: string;
  icon: keyof typeof icons;
  says: string;
  picks: Pick[];
}

const GROUPS: [View["group"], string][] = [["workspace", "Project"], ["status", "Status"], ["none", "None"]];
const SORTS: [View["sort"], string][] = [["used", "Last activity"], ["name", "Name"], ["status", "Status"]];
const SHOWS = [["repository", "Repository"], ["branch", "Branch"], ["time", "Time"], ["archived", "Archived"]] as const;

const WIDTH = 236;

/** How the sidebar is grouped, ordered, and filtered. */
export function ViewMenu({ desk, isOpen, button, close }: { desk: Desk; isOpen: boolean; button: () => Element | null; close: () => void }) {
  const { view } = desk;
  const [open, setOpen] = useState<string | null>(null);
  const [top, setTop] = useState(0);
  const keys = useMenuKeys<HTMLDivElement>(isOpen);
  const side = useRef<HTMLDivElement>(null);
  useBelow(isOpen, button, keys.ref);
  useEffect(() => {
    if (!isOpen) setOpen(null);
  }, [isOpen]);

  const one = <T,>(names: [T, string][], now: T, set: (value: T) => void): Pick[] =>
    names.map(([value, name]) => ({ name, isOn: value === now, pick: () => set(value) }));
  const several = <T,>(names: [T, string][], now: T[], set: (all: T[]) => void): Pick[] => [
    { name: "Any", isOn: !now.length, pick: () => set([]) },
    ...names.map(([value, name]): Pick => ({
      name, isOn: now.includes(value),
      pick: () => set(now.includes(value) ? now.filter((it) => it !== value) : names.map(([it]) => it).filter((it) => it === value || now.includes(it))),
    })),
  ];
  const says = (picks: Pick[]) => {
    const names = picks.slice(1).filter((it) => it.isOn).map((it) => it.name);
    return names.length > 2 || names.join(", ").length > 14 ? `${names.length} chosen` : names.join(", ");
  };
  const states = several(Object.entries(STATES) as [State, string][], view.states, (all) => desk.arrange({ states: all }));
  // One that no session is on any more can still be taken away.
  const known = [...new Set([...desk.branches, ...view.branches])];
  const branches = several(known.map((it): [string, string] => [it, it]), view.branches, (all) => desk.arrange({ branches: all }));
  const from = several<From>(
    [["app", "App"], ...(desk.showsTerminal ? [["terminal", "Terminal"] as [From, string]] : []), ["automation", "Automation"]],
    view.from, (all) => desk.arrange({ from: all }),
  );
  // Without a sign-in there are none to look at.
  const hasPulls = (!!desk.github && desk.github.via !== "none") || view.sort === "pull" || view.pulls.length > 0;
  const sorts = hasPulls ? [...SORTS, ["pull", "Pull request"] as [View["sort"], string]] : SORTS;
  const pulls = several<View["pulls"][number]>([...PULLS, ["none", "None"]], view.pulls, (all) => desk.arrange({ pulls: all }));
  const subs: Sub[] = [
    { id: "group", name: "Group by", icon: "layers", says: GROUPS.find(([it]) => it === view.group)![1], picks: one(GROUPS, view.group, (group) => desk.arrange({ group })) },
    { id: "sort", name: "Sort by", icon: "arrow-up-down", says: sorts.find(([it]) => it === view.sort)![1], picks: one(sorts, view.sort, (sort) => desk.arrange({ sort })) },
    {
      id: "show", name: "Show", icon: "eye", says: "",
      picks: SHOWS.map(([key, name]): Pick => ({ name, isOn: view[key], pick: () => desk.arrange({ [key]: !view[key] }) })),
    },
    { id: "status", name: "Status", icon: "message-circle", says: says(states), picks: states },
    { id: "branch", name: "Branch", icon: "git-branch", says: says(branches), picks: branches },
    ...(hasPulls ? [{ id: "pull", name: "Pull request", icon: "git-pull-request", says: says(pulls), picks: pulls } as Sub] : []),
    { id: "from", name: "Started in", icon: "square-terminal", says: says(from), picks: from },
  ];
  const now = subs.find((it) => it.id === open);
  // It keeps what it showed while it closes.
  const last = useRef(now);
  if (now) last.current = now;
  const shown = now ?? last.current;

  const show = (id: string, button: HTMLElement) => {
    setTop(keys.ref.current!.offsetTop + button.offsetTop - 6);
    setOpen(id);
  };
  useLayoutEffect(() => {
    const it = side.current;
    if (!it || !now) return;
    const most = innerHeight - 24 - it.offsetHeight;
    if (top > most) setTop(Math.max(8, most));
  }, [now?.id, now?.picks.length, top]);
  const intoSide = (event: React.KeyboardEvent, id: string) => {
    if (event.key !== "ArrowRight") return;
    event.preventDefault();
    show(id, event.currentTarget as HTMLElement);
    requestAnimationFrame(() => side.current?.querySelector("button")?.focus());
  };
  const row = (it: Sub) => (
    <button
      key={it.id} type="button" className={`opt sub ${open === it.id ? "on" : ""}`} aria-expanded={open === it.id} data-sub={it.id}
      onMouseEnter={(event) => show(it.id, event.currentTarget)} onClick={(event) => show(it.id, event.currentTarget)} onKeyDown={(event) => intoSide(event, it.id)}
    >
      <Ui of={it.icon} size={15} stroke={1.4} color="var(--dim)" />
      <span style={{ flex: 1, textAlign: "left" }}>{it.name}</span>
      <span className="v cut">{it.says}</span>
      <Icon of="CHEV" />
    </button>
  );
  const act = (name: string, icon: keyof typeof icons, does: () => void, isOff = false) => (
    <button type="button" className="opt sub" disabled={isOff} onMouseEnter={() => setOpen(null)} onClick={does}>
      <Ui of={icon} size={15} stroke={1.4} color="var(--dim)" />
      <span style={{ flex: 1, textAlign: "left" }}>{name}</span>
    </button>
  );
  return (
    <>
      <div
        {...keys} className={`glass pop tr ${isOpen ? "on" : ""}`} role="group" aria-label="Group, sort and filter" inert={!isOpen}
        style={{ position: "absolute", top: 0, left: 0, width: WIDTH, boxSizing: "border-box", borderRadius: 16, padding: 6, outline: "none" }}
      >
        {subs.slice(0, 3).map(row)}
        <div className="sepl" />
        <h3 className="mh">Filters</h3>
        {subs.slice(3).map(row)}
        <div className="sepl" />
        {act("Reset filters", "rotate-ccw", () => desk.arrange({ states: [], branches: [], from: [], pulls: [] }), !isFiltered(view))}
        <div className="sepl" />
        {act(desk.areClosed ? "Expand all" : "Collapse all", "chevrons-down-up", () => desk.toggleAll(), view.group !== "workspace")}
        {act("Mark all as read", "check-check", () => { close(); desk.manage.readAll(); })}
      </div>
      <div
        ref={side} className={`glass pop tl2 ${isOpen && now ? "on" : ""}`} role="group" aria-label={shown?.name} inert={!isOpen || !now}
        onKeyDown={(event) => {
          const all = [...event.currentTarget.querySelectorAll("button")];
          const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
          if (by) all[(all.indexOf(document.activeElement as HTMLButtonElement) + by + all.length) % all.length]?.focus();
          else if (event.key === "ArrowLeft") keys.ref.current?.querySelector<HTMLElement>(`[data-sub="${open}"]`)?.focus();
          else return;
          event.preventDefault();
          event.stopPropagation();
        }}
        style={{ position: "absolute", top, left: (keys.ref.current?.offsetLeft ?? 0) + WIDTH + 4, width: 196, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5 }}
      >
        <div className="scroll" style={{ maxHeight: "min(330px,60vh)", overflowY: "auto" }}>
          {shown?.picks.map((it) => (
            <button key={it.name} type="button" className="opt" aria-pressed={it.isOn} title={it.name} onClick={it.pick}>
              <span style={{ width: 14, flex: "none", display: "flex" }}>{it.isOn && <Icon of="TICK" />}</span>
              <span className="cut">{it.name}</span>
            </button>
          ))}
        </div>
      </div>
    </>
  );
}
