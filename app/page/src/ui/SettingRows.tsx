import { type CSSProperties, type KeyboardEvent, type ReactNode, createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Adding, type Choice, type Control, type Group, type Listed, type Numbered, type Row, numberIn } from "../model/pages";
import { linesOf, wantsSearch } from "../model/listing";
import type { PanelHost } from "../model/quick";
import { KEY_HINT } from "../model/shortcut";
import { KeyRecorder, useRecorder } from "./KeyRecorder";
import { ShortcutSetting } from "./ShortcutSetting";
import { GAP, edgesOf } from "./below";
import { Icon, Line, Logo, ServerLogo, SpaceIcon, Ui } from "./icons";
import { Segments } from "./Segments";
import { Heading, More, Search, useLit } from "./menus";

/** Groups of settings, as the pages of the settings and the forms in them have them. */
export function Groups({ groups, go, none }: { groups: Group[]; go: (page: string) => void; none?: string }) {
  if (!groups.length && none) return <p className="none">{none}</p>;
  return groups.filter((it) => it.rows.length || it.adding).map((group) => (
    <section key={group.name} aria-label={group.name || undefined}>
      {group.name && <h3>{group.name}</h3>}
      <div className="card2">
        {group.isSample && <Sample />}
        {group.rows.map((row) => <Setting key={row.id} row={row} go={go} />)}
        {group.adding && <Add key={group.adding.id} adding={group.adding} />}
      </div>
      {group.note && <p className="p2" style={{ margin: "8px 14px 0" }}>{group.note}</p>}
    </section>
  ));
}

/** What takes a new shortcut for the quick window. */
export const PanelOf = createContext<PanelHost | null>(null);

function KeySetting({ row, at, panel }: { row: Row; at: string | undefined; panel: PanelHost }) {
  const recorder = useRecorder(panel);
  return (
    <div className="srow" role="group" aria-label={row.label}>
      <span style={{ flex: 1, minWidth: 0 }}>
        <span className="lb">{row.label}</span>
        <span className="hp">{recorder.isOn && !recorder.why ? KEY_HINT : row.help}</span>
        {recorder.why && <span className="hp bd" role="alert">{recorder.why}</span>}
      </span>
      <KeyRecorder is={recorder} name={row.label} at={at} />
      {at && <button type="button" className="ib" aria-label={`Remove ${row.label}`} title="Remove" onClick={() => void panel.takeKey(null)}><Icon of="X" /></button>}
    </div>
  );
}

function Setting({ row, go }: { row: Row; go: (page: string) => void }) {
  const { act, control } = row;
  const panel = useContext(PanelOf);
  if (control?.is === "key") return panel && <KeySetting row={row} at={control.at} panel={panel} />;
  if (control?.is === "shortcut") return <ShortcutSetting label={row.label} panel={panel} {...control} />;
  if (control?.is === "area")
    return (
      <div className="srow">
        <Kept control={control}>
          {(field) => (
            <textarea
              className={`area scroll ${control.isLow ? "low" : ""}`} aria-label={row.label} placeholder={control.hint} spellCheck={!control.isCode}
              style={control.isCode ? { fontFamily: "var(--code)" } : undefined} {...field}
            />
          )}
        </Kept>
      </div>
    );
  if (control?.is === "pair") return <Pair label={row.label} {...control} />;
  return (
    <div className="srow" role="group" aria-label={row.label}>
      {row.provider && <span className="tile"><Logo provider={row.provider} size={19} /></span>}
      {row.space && <span className="tile"><SpaceIcon icon={row.space.icon ?? null} color={row.space.color ?? null} size={17} /></span>}
      {row.server !== undefined && <span className="tile"><ServerLogo of={row.server} /></span>}
      {row.icon && <span className="tile"><Ui of={row.icon} size={17} color={row.isWarning ? "var(--need)" : "var(--dim)"} /></span>}
      <span style={{ flex: 1, minWidth: 0 }}>
        <span className={`lb ${row.isCode ? "cd" : ""}`}>{row.label}</span>
        {row.code && <span className="cod">{row.code}</span>}
        {row.help && <span className="hp">{row.help}</span>}
        {row.more && <span className="hp">{row.more.text}{row.more.warns && <span style={{ color: "var(--need)" }}>{row.more.warns}</span>}</span>}
        {row.warn && <span className="wrn">{row.warn}</span>}
        {row.bad && <span className="hp bd" role="alert">{row.bad}</span>}
      </span>
      {row.text && row.isKey ? <span className="kbd">{row.text}</span> : row.text && <span style={{ color: row.isTextBad ? "var(--bad)" : "var(--dim)", whiteSpace: "nowrap", fontVariantNumeric: "tabular-nums" }}>{row.text}</span>}
      {control && <Changer control={control} label={row.label} isFixed={row.isFixed === true} />}
      {act && <button type="button" className="ch lt" aria-label={`${act.name} ${row.label}`} onClick={() => ("go" in act ? go(act.go) : act.run())}>{act.name}</button>}
      {row.flip && <Changer control={{ is: "switch", ...row.flip }} label={row.label} isFixed={false} />}
      {row.remove && <button type="button" className="ib" aria-label={`Remove ${row.label}`} title="Remove" onClick={row.remove}><Icon of="X" /></button>}
    </div>
  );
}

export function Changer({ control, label, isFixed }: { control: Control; label: string; isFixed: boolean }) {
  switch (control.is) {
    case "switch":
      return (
        <button
          type="button" role="switch" className={`sw2 ${control.on ? "on" : ""}`} aria-checked={control.on} aria-label={label}
          disabled={isFixed} onClick={() => control.set(!control.on)}
        >
          <i />
        </button>
      );
    case "segments":
      return (
        <Segments label={label}>
          {control.choices.map((it) => (
            <button
              key={it.id} type="button" className={`sg ${it.id === control.at ? "on" : ""}`} aria-pressed={it.id === control.at}
              disabled={isFixed} onClick={() => it.id !== control.at && control.set(it.id)}
            >
              {it.name}
            </button>
          ))}
        </Segments>
      );
    case "key": case "shortcut": case "area": case "pair": return null;
    case "text":
      return (
        <Kept control={control}>
          {(field) => (
            <input
              type={control.isSecret ? "password" : "text"} className={`well fld ${control.keeps ? "" : "long"}`} aria-label={label} placeholder={control.hint} spellCheck={false}
              autoComplete="off" autoCapitalize="off" autoCorrect="off" disabled={isFixed} style={control.isCode ? { fontFamily: "var(--code)" } : undefined} {...field}
            />
          )}
        </Kept>
      );
    case "number": return <NumberField {...{ control, label, isFixed }} />;
    case "menu": return <Menu {...{ control, label, isFixed }} />;
  }
}

/** What a field of text has. With `keeps` the text counts once the field is left, or the page goes. */
function Kept({ control: { at, keeps, set }, children }: {
  control: { at: string; keeps?: boolean; set: (text: string) => void };
  children: (field: { value: string; onChange: (event: { target: { value: string } }) => void; onBlur?: () => void; onKeyDown?: (event: KeyboardEvent) => void }) => ReactNode;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const keep = () => {
    if (draft !== null && draft !== at) set(draft);
    setDraft(null);
  };
  const last = useRef(keep);
  last.current = keep;
  useEffect(() => () => last.current(), []);
  if (!keeps) return children({ value: at, onChange: (event) => set(event.target.value) });
  return children({
    value: draft ?? at, onChange: (event) => setDraft(event.target.value), onBlur: keep,
    onKeyDown: (event) => {
      if (event.key === "Enter" && event.currentTarget.tagName === "INPUT" && !event.nativeEvent.isComposing) keep();
      else if (event.key === "Escape" && draft !== null) setDraft(null);
      else return;
      event.preventDefault();
      event.stopPropagation();
    },
  });
}

/** A header or a variable: its name, its value, and whether that is a secret. */
function Pair({ label, name, value, hint, isSecret, isKept, set }: { label: string } & Omit<Extract<Control, { is: "pair" }>, "is">) {
  const field = { type: "text", className: "well fld", spellCheck: false, autoComplete: "off", autoCapitalize: "off", autoCorrect: "off" } as const;
  return (
    <div className="srow">
      <span className="pair" role="group" aria-label={name || label}>
        <input {...field} aria-label={`${label} name`} placeholder={hint} value={name} onChange={(event) => set({ name: event.target.value })} />
        <input
          {...field} type={isSecret ? "password" : "text"} aria-label={`${label} value`} placeholder={isKept ? "Stays as it is" : "Value"} value={value}
          onChange={(event) => set({ value: event.target.value })}
        />
        <button
          type="button" className={`ib ${isSecret ? "on" : ""}`} aria-label="Secret" aria-pressed={isSecret} disabled={isKept}
          title={isSecret ? "Kept as a secret" : "Saved in the settings file"} onClick={() => set({ isSecret: !isSecret })}
        >
          <Ui of="lock-keyhole" size={16} />
        </button>
        <button type="button" className="ib" aria-label={`Remove this ${label.toLowerCase()}`} title="Remove" onClick={() => set(null)}><Icon of="X" /></button>
      </span>
    </div>
  );
}

/** A number to type. It counts once the field is left, or with Return and the arrow keys. */
function NumberField({ control, label, isFixed }: { control: Numbered; label: string; isFixed: boolean }) {
  const { at, unit, none, from, to = Infinity, step } = control;
  const [draft, setDraft] = useState<string | null>(null);
  const written = at === null ? "" : unit === "$" && !Number.isInteger(at) ? at.toFixed(2) : at.toLocaleString("en-US");
  const typed = draft === null ? at : numberIn(draft);
  const isEmpty = draft?.trim() === "";
  const isWrong = draft !== null && typed === null && !(isEmpty && none);
  const set = (value: number | null) => {
    const next = value === null ? null : Math.min(Math.max(value, from), to);
    if (next !== at) control.set(next);
  };
  const keep = () => {
    if (draft !== null && !isWrong) set(isEmpty ? null : typed);
    setDraft(null);
  };
  const by = (sign: number) => {
    set(Math.max((typed ?? 0) + sign * step, from));
    setDraft(null);
  };
  const keys = (event: KeyboardEvent) => {
    if (event.key === "Enter") keep();
    else if (event.key === "Escape" && draft !== null) setDraft(null);
    else if (event.key === "ArrowUp") by(1);
    else if (event.key === "ArrowDown") by(-1);
    else return;
    event.preventDefault();
    event.stopPropagation();
  };
  return (
    <span className="numb">
      <label className={`well ${isWrong ? "wrong" : ""}`}>
        {unit === "$" && at !== null && <i>$</i>}
        <input
          type="text" inputMode="decimal" aria-label={label} aria-invalid={isWrong} placeholder={none} disabled={isFixed} spellCheck={false}
          autoComplete="off" value={draft ?? written} onChange={(event) => setDraft(event.target.value)} onBlur={keep} onKeyDown={keys}
          onFocus={(event) => event.target.select()}
        />
        {unit === "pt" && <i>pt</i>}
      </label>
      {!none && (
        <span className="well steps2">
          {[1, -1].map((sign) => (
            <button
              key={sign} type="button" tabIndex={-1} aria-label={`${sign > 0 ? "Larger" : "Smaller"} ${label.toLowerCase()}`}
              disabled={isFixed || at === (sign > 0 ? to : from)} onClick={() => by(sign)}
            >
              <Line d={sign > 0 ? "M5 9.500l3-3 3 3" : "M5 6.500l3 3 3-3"} size={12} stroke={1.500} />
            </button>
          ))}
        </span>
      )}
    </span>
  );
}

/** What stays free between a menu and the edge of the window. */
const EDGE = 10;

function Menu({ control, label, isFixed }: { control: Listed; label: string; isFixed: boolean }) {
  const [spot, setSpot] = useState<{ isBelow: boolean; style: CSSProperties } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const search = useRef<HTMLInputElement>(null);
  const [words, setWords] = useState("");
  const [opened, setOpened] = useState<ReadonlySet<string>>(new Set());
  const { lit, setLit, lights } = useLit();
  const hasSearch = wantsSearch(control.choices);
  const lines = linesOf(control.choices, words, opened);
  const now = control.choices.find((it) => it.id === control.at);
  const isOpen = spot !== null;
  const close = () => {
    setSpot(null);
    button.current?.focus();
  };
  const open = () => {
    setLit(null);
    setWords("");
    setOpened(new Set());
    const it = edgesOf(button.current!);
    const below = innerHeight - it.bottom - GAP - EDGE;
    const above = it.top - GAP - EDGE;
    const isBelow = Math.min(list.current!.scrollHeight, 360) <= below || below > above;
    setSpot({
      isBelow,
      style: {
        right: innerWidth - it.right, ["--room" as string]: `${Math.min(isBelow ? below : above, 360)}px`,
        ...(isBelow ? { top: it.bottom + GAP } : { bottom: innerHeight - it.top + GAP }),
      },
    });
  };
  useLayoutEffect(() => {
    if (!isOpen) return;
    const at = list.current!.querySelector<HTMLElement>('[aria-pressed="true"]') ?? list.current!.querySelector("button");
    at?.scrollIntoView({ block: "center" });
    (search.current ?? at)?.focus({ preventScroll: true });
    const shut = () => setSpot(null);
    window.addEventListener("resize", shut);
    return () => window.removeEventListener("resize", shut);
  }, [isOpen]);
  const keys = (event: KeyboardEvent) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (event.key === "Escape") close();
    else if (event.key === "Enter" && event.target === search.current) list.current!.querySelector<HTMLElement>(".opt")?.click();
    else if (by) {
      const all = [...(search.current ? [search.current] : []), ...list.current!.querySelectorAll("button")];
      all[Math.min(Math.max(all.indexOf(document.activeElement as HTMLButtonElement) + by, 0), all.length - 1)]?.focus();
    } else return;
    event.preventDefault();
    event.stopPropagation();
  };
  return (
    <span>
      <button
        ref={button} type="button" className="ch lt" aria-label={`${label}: ${now?.name ?? control.at}`} aria-expanded={isOpen}
        disabled={isFixed} onClick={() => (isOpen ? close() : open())}
      >
        <span className="cut">{now?.name ?? (control.at || "Choose…")}</span>
        <Line d="M5 6.200 8 3.200l3 3M5 9.800l3 3 3-3" size={12} stroke={1.4} />
      </button>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={close} />}
      <div
        className={`glass pop fmenu ${spot?.isBelow === false ? "brt" : "tr"} ${isOpen ? "on" : ""}`} role="group" aria-label={label}
        inert={!isOpen} style={{ width: hasSearch ? 260 : 220, zIndex: 9, ...spot?.style }} onMouseLeave={() => setLit(null)} onKeyDown={keys}
      >
        {hasSearch && <Search field={search} label={label} words={words} set={(to) => { setWords(to); setLit(null); }} />}
        <div ref={list} className="opts lit1 scroll">
          {lines.map((line) => "more" in line
            ? (
              <More
                key={`more ${line.of}`} count={line.more} isLit={lit === `more ${line.of}`} lights={lights(`more ${line.of}`)}
                open={() => setOpened(new Set([...opened, line.of]))}
              />
            ) : (
              <Option
                key={line.it.id} it={line.it} group={line.group} isOn={line.it.id === control.at} isLit={lit === line.it.id} lights={lights(line.it.id)}
                pick={() => { close(); if (line.it.id !== control.at) control.set(line.it.id); }}
              />
            ))}
          {!lines.length && <p className="fhd">Nothing is called that</p>}
        </div>
      </div>
    </span>
  );
}

const Option = ({ it, group, isOn, isLit, lights, pick }: {
  it: Choice; group: string | undefined; isOn: boolean; isLit: boolean; lights: ReturnType<ReturnType<typeof useLit>["lights"]>; pick: () => void;
}) => (
  <>
    {group && <Heading name={group} provider={it.provider} />}
    <button type="button" className={`opt ${isLit ? "hov" : ""}`} aria-pressed={isOn} style={{ fontFamily: it.face }} {...lights} onClick={pick}>
      <span style={{ width: 15, flex: "none", display: "flex" }}>{isOn && <Icon of="TICK" />}</span>
      <span className="cut">{it.name}</span>
    </button>
  </>
);

/** The line at the end of a list. It opens into a field for one more. */
function Add({ adding }: { adding: Adding }) {
  const [isOpen, setOpen] = useState(false);
  const [kind, setKind] = useState(adding.kinds[0]!.id);
  const [text, setText] = useState("");
  const field = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (isOpen) field.current?.focus();
  }, [isOpen, kind]);
  const leave = () => {
    setOpen(false);
    setText("");
  };
  const add = () => {
    if (!text.trim()) return;
    adding.add(kind, text.trim());
    leave();
  };
  if (!isOpen)
    return (
      <div className="srow">
        <span className="lb" style={{ flex: 1 }}>{adding.label}</span>
        <button type="button" className="ch lt" aria-label={`Add ${adding.label.toLowerCase()}`} onClick={() => setOpen(true)}>Add</button>
      </div>
    );
  return (
    <form
      className="srow adds" onSubmit={(event) => { event.preventDefault(); add(); }}
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.preventDefault();
        event.stopPropagation();
        leave();
      }}
    >
      {adding.kinds.length > 1 && (
        <Changer
          control={{ is: "segments", at: kind, choices: adding.kinds, set: setKind }} label="What it is about" isFixed={false}
        />
      )}
      <input
        ref={field} type="text" className="well fld" spellCheck={false} autoCapitalize="off" autoCorrect="off"
        aria-label={adding.kinds.find((it) => it.id === kind)!.name} placeholder={adding.kinds.find((it) => it.id === kind)!.hint}
        style={{ fontFamily: "var(--code)" }} value={text} onChange={(event) => setText(event.target.value)}
      />
      <button type="button" className="ch lt" onClick={leave}>Cancel</button>
      <button type="submit" className="ch lt" disabled={!text.trim()}>Add</button>
    </form>
  );
}

/** A reply and lines of code, as the chosen fonts draw them, on the ground that the panel has. */
const Sample = () => (
  <div className="fsm" role="img" aria-label="How it looks">
    <p className="p">The limiter goes right after <code>auth.rs</code>. Each key gets its own bucket.</p>
    <div className="codes">
      <div className="ln"><span className="n">41</span><span className="k" /><span><span className="kc">{"/// Takes one token, or says how long to wait."}</span></span></div>
      <div className="ln d"><span className="n">42</span><span className="k">−</span><span><span className="kk">fn</span> <span className="kf">take</span>(&amp;self) -&gt; <span className="kt">bool</span> {"{"}</span></div>
      <div className="ln a"><span className="n">42</span><span className="k">+</span><span><span className="kk">fn</span> <span className="kf">take</span>(&amp;self, <span className="kv">key</span>: <span className="kt">ApiKey</span>) -&gt; <span className="kt">Wait</span> {"{"}</span></div>
      <div className="ln"><span className="n">43</span><span className="k" /><span>{"    "}<span className="kk">let</span> <span className="kv">now</span> = <span className="kt">Instant</span>::<span className="kf">now</span>();</span></div>
    </div>
  </div>
);
