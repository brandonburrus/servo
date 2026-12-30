import type * as Servo from "servo-protocol";
import { type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { choicesOf, linesOf, wantsSearch } from "../model/listing";
import type { Place } from "../model/place";
import { isShell } from "../model/typed";
import { MODES, cost, effortName } from "../model/words";
import { Icon, Logo, SpaceIcon, Ui } from "./icons";
import { ModelCard } from "./ModelCard";

interface Option {
  id: string;
  name: string;
  icon?: ReactNode;
  about?: string;
  group?: string | undefined;
  isRare?: boolean;
  isApart?: boolean;
  isOn: boolean;
  model?: Servo.OfferedModel;
  /** A page of the settings with more about it. */
  more?: string;
  pick: () => void;
}
type Kind = "Model" | "Effort" | "Permission mode" | "Project";
const WIDTHS: Record<Kind, number> = { Model: 260, Effort: 212, "Permission mode": 330, Project: 212 };

const BARS = ["signal-zero", "signal-low", "signal-medium", "signal-high", "signal"] as const;
const LEVELS = ["low", "medium", "high", "xhigh", "max"];
/** The bars of a level, or where it stands among the others when Servo names one of its own. */
const barsOf = (level: string, at: number, all: number) => {
  const known = LEVELS.indexOf(level);
  return BARS[known >= 0 ? known : Math.round((at / Math.max(all - 1, 1)) * 4)]!;
};

const HEAT = [[30, "--h1"], [50, "--h2"], [70, "--h3"], [90, "--h4"]] as const;
/** From green up to 30%, over yellow and orange, to red from 90%. */
export function heat(part: number): string {
  if (part <= 30) return "var(--h1)";
  if (part >= 90) return "var(--h4)";
  const at = HEAT.findIndex(([to]) => part <= to);
  const [low, from] = HEAT[at - 1]!;
  const [high, to] = HEAT[at]!;
  return `color-mix(in oklab,var(${to}) ${Math.round(((part - low) / (high - low)) * 100)}%,var(${from}))`;
}

/** What stays free between a menu, its button, and the edge of the window. */
const AWAY = 4;
const EDGE = 10;
/** How high the field over a long list is. */
const FIND = 44;

/** The field over a menu with many choices. */
export const Search = ({ field, label, words, set }: {
  field: RefObject<HTMLInputElement | null>; label: string; words: string; set: (words: string) => void;
}) => (
  <label className="well mfind">
    <Icon of="FIND" />
    <input
      ref={field} type="text" aria-label={`Search: ${label}`} placeholder="Search" spellCheck={false} autoComplete="off" autoCorrect="off"
      value={words} onChange={(event) => set(event.target.value)}
    />
  </label>
);

/** The line that opens the rest of a group. */
export const More = ({ count, open }: { count: number; open: () => void }) => (
  <button type="button" className="opt more1" onClick={open}><Icon of="DOWN" />{count} more</button>
);

export function Under({ at, desk, place, offers, load }: {
  at: Conversation; desk: Desk; place: Place; offers: Servo.ModelOffers | null; load: () => void;
}) {
  const [open, setOpen] = useState<Kind | null>(null);
  // It keeps what it showed while it closes.
  const [last, setLast] = useState<Kind>("Model");
  const [spot, setSpot] = useState<{ isBelow: boolean; style: CSSProperties }>({ isBelow: false, style: { bottom: 0 } });
  const menu = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  const [pointed, setPointed] = useState<string | null>(null);
  const search = useRef<HTMLInputElement>(null);
  const [words, setWords] = useState("");
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const toggle = (kind: Kind) => () => {
    if (kind === "Model" && hasNone) return desk.setUp(at);
    const next = open === kind ? null : kind;
    setOpen(next);
    setPointed(null);
    setWords("");
    setOpened(new Set());
    if (next) setLast(next);
    if (kind === "Model") load();
  };

  const { menu: asked } = place;
  const calls = useRef(asked?.calls ?? 0);
  useEffect(() => {
    // A command opens a menu, such as `/model`.
    if (!asked || asked.calls === calls.current) return;
    calls.current = asked.calls;
    setOpen(asked.kind);
    setLast(asked.kind);
    setPointed(null);
    setWords("");
    setOpened(new Set());
    if (asked.kind === "Model") load();
  }, [asked?.calls]);

  const { inside, info } = at;
  const home = inside?.of ?? at;
  const current = (at.isNew ? at.chosen.model : null) ?? at.modelName ?? (offers?.current || null);
  /** No provider is set up, so there is nothing to choose from. */
  const hasNone = at.isNew && offers?.providers.length === 0;
  const known = offers?.providers
    .flatMap((it) => it.models.map((model) => ({ provider: it, model, name: `${it.name}/${model.id}` })))
    .find((it) => it.name === current);
  const provider = known?.provider.name ?? current?.split("/")[0] ?? "";
  const modelName = known?.model.display_name ?? current?.split("/").slice(1).join("/") ?? (hasNone ? "Choose a model" : "Model");
  const { levels: efforts, current: effort } = at.efforts(offers);
  const mode = MODES.find(([id]) => id === (at.isNew ? (at.chosen.mode ?? at.usualMode) : home.mode));

  const options = (kind: Kind): Option[] => {
    switch (kind) {
      case "Model":
        return choicesOf(offers?.providers ?? [], current, (it) => it.display_name ?? it.name).map((it) => ({
          ...it, icon: <Logo provider={it.provider} size={15} />, isOn: it.id === current,
          pick: () => void at.set({ model: it.id }).then(load),
        }));
      case "Effort":
        return efforts.map((it, n) => ({
          id: it, name: effortName(it), isOn: it === effort, pick: () => void at.set({ effort: it }),
          icon: <Ui of={barsOf(it, n, efforts.length)} color="var(--dim)" />,
        }));
      case "Permission mode":
        return MODES.map(([id, name, icon, about]) => ({
          id, name, about, icon: <Ui of={icon} color="var(--dim)" />, isOn: id === mode?.[0],
          ...(id === "auto" ? { more: "permissions" } : {}),
          pick: () => void home.set({ mode: id }),
        }));
      case "Project":
        return [
          ...desk.lists.groups.filter((it) => !it.isMissing).map((it) => ({
            id: it.root, name: it.name, icon: <SpaceIcon icon={it.icon} color={it.color} />,
            isOn: it.root === at.root, pick: () => at.chooseRoot(it.root),
          })),
          {
            id: "new", name: "New project…", icon: <Ui of="folder-plus" color="var(--dim)" />, isApart: true,
            isOn: false, pick: () => place.projects(true),
          },
          {
            id: "", name: "Choose a folder…", icon: <Ui of="folder-open" color="var(--dim)" />,
            isOn: false, pick: () => void place.chooseFolder(),
          },
        ];
    }
  };

  const space = desk.space(at.root);
  const used = at.context?.used;
  const room = at.context?.window;
  const part = used != null && room ? Math.round(Math.min(used / room, 1) * 100) : null;
  const button = (kind: Kind, className: string, children: ReactNode) => (
    <button type="button" className={`tx ${className}`} aria-label={kind} aria-expanded={open === kind} title={kind} onClick={toggle(kind)}>
      {children}<Icon of="DOWN" />
    </button>
  );
  const width = WIDTHS[last];
  const all = options(last);
  const hasSearch = last === "Model" && wantsSearch(all);
  const lines = linesOf(all, hasSearch ? words : "", opened);
  useEffect(() => {
    if (open) search.current?.focus({ preventScroll: true });
  }, [open, hasSearch]);
  const keys = (event: KeyboardEvent) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (event.key === "Enter" && event.target === search.current) menu.current!.querySelector<HTMLElement>(".opt")?.click();
    else if (by) {
      const stops = [...menu.current!.querySelectorAll<HTMLElement>("input,.opt")];
      stops[Math.min(Math.max(stops.indexOf(document.activeElement as HTMLElement) + by, 0), stops.length - 1)]?.focus();
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };
  // Below its button when it has room there, and otherwise where there is more.
  useLayoutEffect(() => {
    if (!open) return;
    const button = bar.current!.querySelector<HTMLElement>(`[aria-label="${open}"]`);
    if (!button) return;
    const place = () => {
      const it = button.getBoundingClientRect();
      const col = menu.current!.offsetParent!.getBoundingClientRect();
      const below = innerHeight - it.bottom - AWAY - EDGE;
      const above = it.top - AWAY - EDGE;
      const list = menu.current!.querySelector(".opts")!;
      const isBelow = Math.min(list.scrollHeight + (hasSearch ? FIND : 0), 0.6 * innerHeight, 520) <= below || below > above;
      const isRight = open === "Project";
      setSpot({
        isBelow,
        style: {
          ["--room" as string]: `${isBelow ? below : above}px`,
          ...(isBelow ? { top: it.bottom - col.top + AWAY } : { bottom: col.bottom - it.top + AWAY }),
          ...(isRight ? { right: col.right - it.right } : { left: Math.max(0, Math.min(it.left - col.left, col.width - width)) }),
        },
      });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [open, lines.length, width]);
  const seen = open === "Model" ? all.find((it) => it.id === pointed) : undefined;
  return (
    <>
      {open && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setOpen(null)} />}
      <div
        ref={menu}
        className={`glass pop ${last === "Project" ? (spot.isBelow ? "tr" : "brt") : spot.isBelow ? "tl2" : "bl"} ${open ? "on" : ""}`}
        role="group" aria-label={last} inert={!open}
        onMouseLeave={() => setPointed(null)} onKeyDown={keys}
        style={{
          position: "absolute", width, ...spot.style,
          boxSizing: "border-box", borderRadius: 16, zIndex: 3,
        }}
      >
        {hasSearch && <Search field={search} label="Model" words={words} set={setWords} />}
        <div className="opts">{lines.map((line) => "more" in line ? (
          <More key={`more ${line.of}`} count={line.more} open={() => setOpened(new Set([...opened, line.of]))} />
        ) : (({ it, group }) => (
          <div key={it.id} style={{ position: "relative" }}>
            {it.isApart && <div className="sepl" />}
            {group && <h3 className="mh">{group}</h3>}
            <button
              type="button" className={`opt ${it.about ? "md2" : ""} ${seen === it ? "hov" : ""}`} aria-pressed={it.isOn}
              onMouseEnter={() => setPointed(it.id)} onFocus={() => setPointed(it.id)}
              onClick={() => {
                setOpen(null);
                if (!it.isOn) it.pick();
                place.toField();
              }}
            >
              {it.icon}
              <span style={{ flex: 1, minWidth: 0 }}>
                <span className="cut" style={{ display: "block" }}>{it.name}</span>
                {it.about && <span className="ds">{it.about}</span>}
              </span>
              {it.isOn && <Icon of="TICK" />}
            </button>
            {it.more && (
              <button
                type="button" className="ib sm" title={`${it.name} settings`} aria-label={`Settings for ${it.name}`}
                style={{ position: "absolute", right: 5, top: 4 }} onClick={() => { setOpen(null); desk.host.openSettings(it.more); }}
              >
                <Ui of="settings" size={15} stroke={1.4} />
              </button>
            )}
          </div>
        ))(line))}
          {!lines.length && <p className="mnote" style={{ paddingTop: 8 }}>No model is called that</p>}
        </div>
        {seen?.model && <ModelCard model={seen.model} isSwitch={!at.isNew && !seen.isOn} isBelow={spot.isBelow} />}
      </div>
      {isShell(at.draft) && <div className="under bangn" style={{ height: 28, padding: "5px 4px 0 14px" }}>Runs in this session's folder. Servo gets the output too</div>}
      <div ref={bar} className="under" style={{ display: "flex", alignItems: "center", gap: 1, padding: "5px 4px 0 8px", height: 28, ...(isShell(at.draft) ? { display: "none" } : {}) }}>
        {/* An agent keeps the model and the effort that it was started with. */}
        {inside && info?.model && <span className="tx" title="The model of this agent"><Logo provider={provider} /><span style={{ color: "var(--ink)" }}>{modelName}</span></span>}
        {inside && info?.effort && <span className="tx" title="The effort of this agent">{effortName(info.effort)}</span>}
        {!inside && button("Model", "", <><Logo provider={provider} /><span style={{ color: "var(--ink)" }}>{modelName}</span></>)}
        {!inside && efforts.length > 0 && button("Effort", "", effortName(effort ?? "effort"))}
        {button("Permission mode", "", mode?.[1] ?? "Mode")}
        <span style={{ flex: 1 }} />
        {at.isNew ? (
          button("Project", "tink", <><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={15} />{desk.nameOf(at.root)}</>)
        ) : (
          <>
            {info?.cost_micros != null && (
              <span className="tx" title="What this agent and those below it cost" style={{ fontVariantNumeric: "tabular-nums" }}>{cost(info.cost_micros * 1e6)}</span>
            )}
            {at.spending?.cost != null && (
              <span className="tx" title="What this session cost" style={{ fontVariantNumeric: "tabular-nums" }}>{cost(at.spending.cost)}</span>
            )}
            {part !== null && (
              <span className="tx" title={`The context is ${part}% full`}>
                <svg aria-hidden width="20" height="20" viewBox="0 0 20 20" fill="none" strokeWidth="3" style={{ transform: "rotate(-90deg)" }}>
                  <circle cx="10" cy="10" r="7.6" style={{ stroke: "var(--fill2)" }} />
                  <circle cx="10" cy="10" r="7.6" pathLength="100" strokeDasharray={`${part} 100`} strokeLinecap="round" className="ring" style={{ stroke: heat(part) }} />
                </svg>
                <span style={{ color: "var(--ink)", fontVariantNumeric: "tabular-nums" }}>{part}%</span>
              </span>
            )}
          </>
        )}
      </div>
    </>
  );
}
