import { type ReactNode, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useBelow } from "./below";
import { spelled } from "../model/seen";
import { Icon } from "./icons";
import { NameField } from "./NameField";
import { useMenuKeys } from "./RowMenu";

/** So much of the next tab stays in sight beside the chosen one. */
const BESIDE = 30;

/** One of several files or pages that are open in the side panel. */
export interface TabOf {
  id: string;
  name: string;
  icon: ReactNode;
  /** What tells it from another one with the same name. */
  apart?: string;
  /** What there is to say of it, after the name. */
  note?: ReactNode;
  /** Where it is, in the list of all. */
  where?: string;
  tip?: string;
  isOn: boolean;
  /** Whether the next file takes its place. */
  isLoose?: boolean;
  isUnsaved?: boolean;
  pick: () => void;
  keep?: () => void;
  /** It is being renamed, and this gets the name, or null when it stays. */
  named?: (name: string | null) => void;
  /** Without this it can't be closed. */
  close?: () => void;
}

const Unsaved = () => <i className="dot" role="img" aria-label="Not saved" style={{ background: "var(--accent)" }} />;

/** A row of tabs. The chosen one stays in sight, an edge with more behind it fades, and a list of all is there when not all fit. */
export function Tabs({ label, all, tabs, children, end, moves }: {
  label: string; all: string; tabs: TabOf[]; children?: ReactNode;
  /** What stands after everything else. */
  end?: ReactNode;
  /** The owner drags the tab `from` to where `to` is. */
  moves?: (from: string, to: string) => void;
}) {
  const strip = useRef<HTMLDivElement>(null);
  const [hasMore, setMore] = useState(false);
  const [isOpen, setOpen] = useState(false);
  const down = useRef<HTMLButtonElement>(null);
  const on = tabs.find((it) => it.isOn);
  const last = useRef<string | null>(null);

  const see = () => {
    const it = strip.current!;
    const room = it.scrollWidth - it.clientWidth;
    it.toggleAttribute("data-l", it.scrollLeft > 1);
    it.toggleAttribute("data-r", it.scrollLeft < room - 1);
    setMore(room > 1);
  };
  const show = (isCalm: boolean) => {
    const it = strip.current!;
    const tab = it.querySelector<HTMLElement>(".tmt.on");
    if (tab) {
      const [first, end] = [tab.offsetLeft - BESIDE, tab.offsetLeft + tab.offsetWidth + BESIDE - it.clientWidth];
      const to = it.scrollLeft > first ? first : it.scrollLeft < end ? end : null;
      if (to !== null) it.scrollTo({ left: Math.max(0, to), behavior: isCalm || matchMedia("(prefers-reduced-motion:reduce)").matches ? "auto" : "smooth" });
    }
    see();
  };
  // The widths follow the names, so a tab that another file took over counts as another one.
  const names = tabs.map((it) => `${it.name} ${it.apart ?? ""}`).join("\n");
  useLayoutEffect(() => {
    show(last.current === null);
    last.current = on?.id ?? null;
  }, [on?.id, names, hasMore]);
  useEffect(() => {
    const eye = new ResizeObserver(() => show(true));
    eye.observe(strip.current!);
    return () => eye.disconnect();
  }, []);

  return (
    <div className="tabrow">
      <div ref={strip} className="tbs scroll" role="group" aria-label={label} onScroll={see}>
        {tabs.map((it) => (
          <span
            key={it.id} className={`tmt ${it.close ? "" : "stays"} ${it.isOn ? "on" : ""} ${it.isLoose ? "pv" : ""} ${it.isUnsaved ? "uns" : ""}`} title={it.tip}
            data-tab={it.id} onAuxClick={(event) => event.button === 1 && it.close?.()}
            onPointerDown={(event) => moves && event.button === 0 && !it.named && drags(event, it.id, moves)}
          >
            {it.named ? <span className="tbn">{it.icon}<NameField name={it.name} label="Name of the tab" allowsNone done={it.named} /></span> : (
              <button type="button" className="tbn" aria-pressed={it.isOn} onClick={it.pick} onDoubleClick={it.keep}>
                {it.icon}<span className="cut">{spelled(it.name)}</span>
                {it.apart && <span className="cut tdir">{spelled(it.apart)}</span>}
                {it.note && <span className="tnote">{it.note}</span>}
              </button>
            )}
            {it.close && <button type="button" className="tbx" aria-label={`Close ${spelled(it.name)}`} onClick={it.close}>{it.isUnsaved && <Unsaved />}<Icon of="X" /></button>}
          </span>
        ))}
      </div>
      {children}
      {hasMore && (
        <button ref={down} type="button" className={`ib sm tmore ${isOpen ? "on" : ""}`} aria-label={all} title={all} aria-expanded={isOpen} onClick={() => setOpen(!isOpen)}><Icon of="DOWN" /></button>
      )}
      {end}
      {isOpen && <All label={all} tabs={tabs} close={() => setOpen(false)} button={() => down.current} />}
    </div>
  );
}

/** Take a tab along with the pointer: it changes places with the next one once the pointer is past the middle of that. */
function drags(event: React.PointerEvent, id: string, moves: (from: string, to: string) => void) {
  const row = event.currentTarget.parentElement!;
  const move = ({ clientX: x }: PointerEvent) => {
    const all = [...row.querySelectorAll<HTMLElement>("[data-tab]")];
    const at = all.findIndex((it) => it.dataset.tab === id);
    const to = all.find((it, n) => {
      const { left, width } = it.getBoundingClientRect();
      return n < at ? x < left + width / 2 : n > at && x > left + width / 2;
    });
    if (at >= 0 && to) moves(id, to.dataset.tab!);
  };
  const stop = new AbortController();
  window.addEventListener("pointermove", move, stop);
  for (const kind of ["pointerup", "pointercancel"]) window.addEventListener(kind, () => stop.abort(), stop);
}

function All({ label, tabs, close, button }: { button: () => Element | null; label: string; tabs: TabOf[]; close: () => void }) {
  const keys = useMenuKeys<HTMLDivElement>(true);
  useBelow(true, button, keys.ref);
  return (
    <>
      <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} />
      <div {...keys} className="glass pop tr on scroll tall" role="group" aria-label={label}>
        {tabs.map((it) => (
          <button key={it.id} type="button" className="opt" aria-pressed={it.isOn} title={it.tip} onClick={() => { close(); it.pick(); }}>
            <span style={{ display: "flex", width: 14, flex: "none" }}>{it.isOn && <Icon of="TICK" />}</span>
            {it.icon}<span className="cut">{spelled(it.name)}</span>
            <span className="cut tdir" style={{ flex: 1, textAlign: "left" }}>{spelled(it.where ?? "")}</span>
            {it.isUnsaved && <Unsaved />}
          </button>
        ))}
      </div>
    </>
  );
}
