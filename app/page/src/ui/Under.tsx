import type * as Servo from "servo-protocol";
import { type CSSProperties, type KeyboardEvent, type ReactNode, type RefObject, useEffect, useLayoutEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { choicesOf, linesOf, wantsSearch } from "../model/listing";
import type { Place } from "../model/place";
import { CHATS_SPACE } from "../model/sidebar";
import { isShell } from "../model/typed";
import { MODES, cost, effortName } from "../model/words";
import { shareOf, tokensFine } from "../model/usage";
import { GAP, edgesOf } from "./below";
import { Bar, Coming } from "./Coming";
import { Icon, Logo, SpaceIcon, Ui } from "./icons";
import { ModelCard } from "./ModelCard";
import { Heading, More, Search, useLit } from "./menus";
import { WidgetEntries } from "./Widgets";

interface Option {
  id: string;
  name: string;
  icon?: ReactNode;
  /** Whose logo stands beside the name of its group. */
  provider?: string;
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

/** What stays free between a menu and the edge of the window. */
const EDGE = 10;
/** How high the field over a long list is. */
const FIND = 44;

export function Under({ at, desk, place, offers, isReading, load }: {
  at: Conversation; desk: Desk; place: Place; offers: Servo.ModelOffers | null; load: () => void;
  /** The models are asked for, and nothing is known of them yet. */
  isReading: boolean;
}) {
  const [open, setOpen] = useState<Kind | null>(null);
  /** Whether the menu of the context is open. */
  const [isFull, setFull] = useState(false);
  // It keeps what it showed while it closes.
  const [last, setLast] = useState<Kind>("Model");
  const [spot, setSpot] = useState<{ isBelow: boolean; style: CSSProperties }>({ isBelow: false, style: { bottom: 0 } });
  const menu = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  const { lit, setLit, lights } = useLit();
  const search = useRef<HTMLInputElement>(null);
  const [words, setWords] = useState("");
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const toggle = (kind: Kind) => () => {
    if (kind === "Model" && hasNone) return desk.setUp(at);
    const next = open === kind ? null : kind;
    setOpen(next);
    setLit(null);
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
    setLit(null);
    setWords("");
    setOpened(new Set());
    if (asked.kind === "Model") load();
  }, [asked?.calls]);

  const { inside, info, now } = at;
  const home = inside?.of ?? at;
  const current = now.model ?? (offers?.current || null);
  /** No provider is set up, so there is nothing to choose from. */
  const hasNone = at.session === null && offers?.providers.length === 0;
  const known = offers?.providers
    .flatMap((it) => it.models.map((model) => ({ provider: it, model, name: `${it.name}/${model.id}` })))
    .find((it) => it.name === current);
  const provider = known?.provider.name ?? current?.split("/")[0] ?? "";
  const modelName = known?.model.display_name ?? current?.split("/").slice(1).join("/") ?? (hasNone ? "Choose a model" : "Model");
  const { levels: efforts, current: effort } = at.efforts(offers);
  const mode = MODES.find(([id]) => id === home.now.mode);

  const options = (kind: Kind): Option[] => {
    switch (kind) {
      case "Model":
        return choicesOf(offers?.providers ?? [], current, (it) => it.display_name ?? it.name).map((it) => ({
          ...it, isOn: it.id === current,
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
          ...[CHATS_SPACE, ...desk.lists.groups.filter((it) => !it.isMissing)].map((it) => ({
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
  /** What stands in the place of a button until Servo has said what it shows. */
  const coming = (kind: Kind, ...wide: number[]) => (
    <button type="button" className="tx" aria-label={kind} aria-busy disabled>
      <Coming label={`Reading the ${kind.toLowerCase()}`} style={{ display: "flex", alignItems: "center", gap: 6 }}>{wide.map((w, n) => <Bar key={n} w={w} h={w < 20 ? w : 10} />)}</Coming>
    </button>
  );
  const width = WIDTHS[last];
  const all = options(last);
  const hasSearch = last === "Model" && wantsSearch(all);
  const lines = linesOf(all, hasSearch ? words : "", opened);
  useEffect(() => {
    // The arrows go on from here.
    if (open) (search.current ?? menu.current)?.focus({ preventScroll: true });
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
      const it = edgesOf(button);
      const col = menu.current!.offsetParent!.getBoundingClientRect();
      const below = innerHeight - it.bottom - GAP - EDGE;
      const above = it.top - GAP - EDGE;
      const list = menu.current!.querySelector(".opts")!;
      const isBelow = Math.min(list.scrollHeight + (hasSearch ? FIND : 0), 0.6 * innerHeight, 520) <= below || below > above;
      const isRight = open === "Project";
      setSpot({
        isBelow,
        style: {
          ["--room" as string]: `${isBelow ? below : above}px`,
          ...(isBelow ? { top: it.bottom - col.top + GAP } : { bottom: col.bottom - it.top + GAP }),
          ...(isRight ? { right: col.right - it.right } : { left: Math.max(0, Math.min(it.left - col.left, col.width - width)) }),
        },
      });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [open, lines.length, width]);
  const seen = open === "Model" ? all.find((it) => it.id === lit) : undefined;
  return (
    <>
      {open && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={() => setOpen(null)} />}
      <div
        ref={menu}
        className={`glass pop ${last === "Project" ? (spot.isBelow ? "tr" : "brt") : spot.isBelow ? "tl2" : "bl"} ${open ? "on" : ""}`}
        role="group" aria-label={last} inert={!open} tabIndex={-1}
        onMouseLeave={() => setLit(null)} onKeyDown={keys}
        style={{
          position: "absolute", width, ...spot.style,
          boxSizing: "border-box", borderRadius: 16, zIndex: 3, outline: "none",
        }}
      >
        {hasSearch && <Search field={search} label="Model" words={words} set={(to) => { setWords(to); setLit(null); }} />}
        <div className="opts lit1">{lines.map((line) => "more" in line ? (
          <More
            key={`more ${line.of}`} count={line.more} isLit={lit === `more ${line.of}`} lights={lights(`more ${line.of}`)}
            open={() => setOpened(new Set([...opened, line.of]))}
          />
        ) : (({ it, group }) => (
          <div key={it.id} style={{ position: "relative" }}>
            {it.isApart && <div className="sepl" />}
            {group && <Heading name={group} provider={it.provider} />}
            <button
              type="button" className={`opt ${it.about ? "md2" : ""} ${it.provider ? "in" : ""} ${lit === it.id ? "hov" : ""}`} aria-pressed={it.isOn}
              {...lights(it.id)}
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
      {part !== null && !at.isNew && <Room at={at} desk={desk} place={place} part={part} isOpen={isFull} bar={bar} close={() => setFull(false)} />}
      {isShell(at.draft) && <div className="under bangn" style={{ height: 28, padding: "5px 4px 0 14px" }}>Runs in this session's folder. Servo gets the output too</div>}
      <div ref={bar} className="under" style={{ display: "flex", alignItems: "center", gap: 1, padding: "5px 4px 0 8px", height: 28, ...(isShell(at.draft) ? { display: "none" } : {}) }}>
        {/* An agent keeps the model and the effort that it was started with. */}
        {inside && info?.model && <span className="tx" title="The model of this agent"><Logo provider={provider} /><span style={{ color: "var(--ink)" }}>{modelName}</span></span>}
        {inside && info?.effort && <span className="tx" title="The effort of this agent">{effortName(info.effort)}</span>}
        {!inside && (isReading ? coming("Model", 14, 92) : button("Model", "", <><Logo provider={provider} /><span style={{ color: "var(--ink)" }}>{modelName}</span></>))}
        {!inside && (isReading ? coming("Effort", 40) : efforts.length > 0 && button("Effort", "", effortName(effort ?? "effort")))}
        {home.isModeComing ? coming("Permission mode", 36) : button("Permission mode", "", mode?.[1] ?? "Mode")}
        <span style={{ flex: 1 }} />
        {at.isNew ? (
          button("Project", "tink", <><SpaceIcon icon={space.icon ?? null} color={space.color ?? null} size={15} />{desk.nameOf(at.root)}</>)
        ) : (
          <>
            {!inside && !at.isBlank && <WidgetEntries at={at} />}
            {info?.cost_micros != null && (
              <span className="tx" title="What this agent and those below it cost" style={{ fontVariantNumeric: "tabular-nums" }}>{cost(info.cost_micros * 1e6)}</span>
            )}
            {at.spending?.cost != null && (
              <span className="tx" title="What this session cost" style={{ fontVariantNumeric: "tabular-nums" }}>{cost(at.spending.cost)}</span>
            )}
            {part !== null && (
              <button type="button" className="tx" aria-label={`Context ${part}% full. Show what is in it`} title={`The context is ${part}% full`} aria-expanded={isFull} data-room onClick={() => setFull(!isFull)}>
                <svg aria-hidden width="20" height="20" viewBox="0 0 20 20" fill="none" strokeWidth="3" style={{ transform: "rotate(-90deg)" }}>
                  <circle cx="10" cy="10" r="7.6" style={{ stroke: "var(--fill2)" }} />
                  <circle cx="10" cy="10" r="7.6" pathLength="100" strokeDasharray={`${part} 100`} strokeLinecap="round" className="ring" style={{ stroke: heat(part) }} />
                </svg>
                <span style={{ color: "var(--ink)", fontVariantNumeric: "tabular-nums" }}>{part}%</span>
              </button>
            )}
          </>
        )}
      </div>
    </>
  );
}

/** A part keeps its color wherever its size puts it. One of a plugin that is not known here is grey. */
const PARTS: Record<string, string> = {
  Conversation: "--c2", "Command output": "--c1", "System prompt": "--c3", Tools: "--c5", Commands: "--c6", "MCP servers": "--c8",
  Skills: "--c9", Agents: "--c7", Workflows: "--c4",
};
const colorOf = (name: string) => `var(${PARTS[name] ?? "--c0"})`;

/** What fills the context, with the way to each step and to more room. */
function Room({ at, desk, place, part, isOpen, bar, close }: {
  at: Conversation; desk: Desk; place: Place; part: number; isOpen: boolean; bar: RefObject<HTMLDivElement | null>; close: () => void;
}) {
  const own = useRef<HTMLDivElement>(null);
  const [spot, setSpot] = useState<CSSProperties>({ bottom: 32, right: 0 });
  useLayoutEffect(() => {
    if (!isOpen) return;
    const place = () => {
      const button = bar.current?.querySelector("[data-room]");
      const col = own.current!.offsetParent!.getBoundingClientRect();
      if (!button) return;
      const it = edgesOf(button);
      setSpot({ bottom: col.bottom - it.top + GAP, right: col.right - it.right });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [isOpen]);
  useEffect(() => {
    if (isOpen) own.current!.focus({ preventScroll: true });
  }, [isOpen]);
  const { used, window: all } = at.context!;
  const parts = (at.context!.parts ?? []).filter((it) => it.tokens > 0).sort((a, b) => b.tokens - a.tokens);
  // A segment of its own for each tiny part would make the bar look fuller than it is, so they share one.
  const large = parts.filter((it) => it.tokens / all! >= 0.005);
  const small = parts.reduce((sum, it) => sum + (large.includes(it) ? 0 : it.tokens), 0);
  return (
    <>
      {isOpen && <button type="button" className="veil" aria-label="Close" style={{ position: "fixed" }} onClick={close} />}
      <div ref={own} className={`glass pop brt rmp ${isOpen ? "on" : ""}`} role="group" aria-label="Context" inert={!isOpen} tabIndex={-1} style={{ position: "absolute", ...spot }}>
        <div><h3 className="ph">{part}% used</h3><span className="sm2">{tokensFine(used!)} / {tokensFine(all!)}</span></div>
        <div className="seg" aria-hidden="true">{large.map((it) => <span key={it.name} style={{ width: `${(it.tokens / all!) * 100}%`, background: colorOf(it.name) }} />)}{small > 0 && <span style={{ width: `${(small / all!) * 100}%`, background: "var(--c0)" }} />}</div>
        {parts.length > 0 && <dl>{parts.map((it) => <div key={it.name}><dt><i style={{ background: colorOf(it.name) }} />{it.name}</dt><dd>{tokensFine(it.tokens)}</dd><dd>{shareOf(it.tokens, all!)}</dd></div>)}</dl>}
        <div>
          <button type="button" className="ch" style={{ flex: 1, textAlign: "center" }} onClick={() => { close(); place.inspect(); }}>Open inspector</button>
          <button type="button" className="ch" onClick={() => { close(); desk.runs(at, "compact", ""); place.toField(); }}>Compact</button>
        </div>
      </div>
    </>
  );
}
