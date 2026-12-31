import { type CSSProperties, type KeyboardEvent, createContext, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Looks, SETTINGS_SOLID, rootOf } from "../model/look";
import { type Adding, type Choice, type Control, type Group, type Listed, type Numbered, BROWSER_OF, PAGES, numberIn, type PageId, type Row, browserOf, found, pagesOf } from "../model/pages";
import { linesOf, wantsSearch } from "../model/listing";
import type { PanelHost } from "../model/quick";
import { KEY_HINT } from "../model/shortcut";
import type { Settings } from "../model/settings";
import { spelled } from "../model/seen";
import { nameOf } from "../model/sidebar";
import { useStore } from "../model/store";
import { Bar, Coming } from "./Coming";
import { KeyRecorder, useRecorder } from "./KeyRecorder";
import { useDrawn } from "./drawn";
import { useLight } from "./light";
import { ClearBrowser } from "./ClearBrowser";
import { GitHubPage } from "./GitHub";
import { GAP, edgesOf } from "./below";
import { Icon, Line, Logo, SpaceIcon, Ui } from "./icons";
import { ProviderForm } from "./ProviderForm";
import { Segments } from "./Segments";
import { Lights } from "./Lights";
import { WidgetDialogs } from "./WidgetDialogs";
import { Workspace } from "./Workspace";
import { useZoomKey } from "./zoom";
import { Heading, More, Search, useLit } from "./menus";

const isPage = (name: string): name is PageId => (PAGES as readonly string[]).includes(name);
const WORKSPACE = "workspace/";
/** A page that can be asked for, or the first. */
const known = (name: string) => (isPage(name) || name.startsWith("provider/") || name.startsWith(BROWSER_OF) || name.startsWith(WORKSPACE) ? name : "general");

/** The window for the settings: its pages at the left, and the one that is chosen beside them. `close` is for where it has no buttons. */
export function SettingsWindow({ settings, looks, first, close }: { settings: Settings; looks: Looks; first: string; close?: () => void }) {
  useStore(settings);
  const server = useStore(settings.server);
  const look = useStore(looks).now;
  const isLight = useLight();
  const [at, setAt] = useState(() => known(first));
  const [text, setText] = useState("");
  const search = useRef<HTMLInputElement>(null);
  const body = useRef<HTMLDivElement>(null);
  const go = (page: string) => {
    setAt(known(page));
    setText("");
  };

  useEffect(() => {
    settings.host.picks((name) => {
      if (name.startsWith("page-")) go(name.slice(5));
      else if (name === "active") void settings.read();
      else if (name === "undo" || name === "redo") document.execCommand(name);
      else looks.zoom(name);
    });
  }, [settings, looks]);
  useZoomKey(looks);
  useLayoutEffect(() => {
    body.current?.scrollTo(0, 0);
  }, [at, text]);
  useEffect(() => {
    // It reads every session, so only once somebody looks.
    if (at === "budgets" && server.state.is === "ready" && !settings.usage) settings.readUsage();
  }, [at, server.state.is, settings]);

  const { profiles } = settings;
  const browsed = profiles && at.startsWith(BROWSER_OF) ? at.slice(BROWSER_OF.length) : null;
  const roots = [...new Set([...settings.spaces.map((it) => it.root), ...(browsed === null ? [] : [browsed])])];
  const isBrowser = !!profiles && (at === "browser" || browsed !== null) && server.state.is === "ready" && settings.isRead;
  useEffect(() => {
    if (!isBrowser) return;
    void profiles!.read(roots);
    // Pages go on in the other window, and Chromium writes down what they keep a while later.
    const timer = setInterval(() => void profiles!.read(roots), BROWSED_AGAIN);
    return () => clearInterval(timer);
  }, [isBrowser, roots.join("\n")]);
  const [clears, setClears] = useState(false);

  const pages = pagesOf(settings, look, (change) => looks.set(change));
  const isSearch = text.trim() !== "";
  const hasTheme = isSearch && THEME_WORDS.includes(text.trim().toLowerCase());
  const provider = at.startsWith("provider/") ? at.slice("provider/".length) : null;
  const root = at.startsWith(WORKSPACE) ? at.slice(WORKSPACE.length) : null;
  const page = root === null ? pages.find((it) => it.id === (provider !== null ? "providers" : browsed !== null ? "browser" : at)) ?? pages[0]! : null;
  const looked = rootOf({ ...look, solid: SETTINGS_SOLID }, isLight);
  const problem = server.state.is === "failed" ? server.state.problem : settings.problem;
  // The window opens at once, with the shape of the page until Servo has said what is set.
  useDrawn((isPainted) => settings.host.drawn(isPainted), true, 0);
  // How the app looks is known before anything is drawn.
  const isWaiting = !settings.isRead && !problem && (isSearch || page?.id !== "look");

  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape" && text) setText("");
    else if (event.key === "f" && event.metaKey) search.current?.select();
    else return;
    event.preventDefault();
  };
  return (
    <div className={looked.className} style={looked.style as CSSProperties} onKeyDown={keys}>
      <div className="win" style={{ position: "absolute", inset: 0 }}><div className="base" aria-hidden style={{ position: "absolute", inset: 0 }} /></div>
      <div className="setw whole">
        <nav
          className="glass scroll" aria-label="Settings pages"
          style={{ margin: "8px 0 8px 8px", width: 212, flex: "none", boxSizing: "border-box", borderRadius: "var(--corner)", padding: "12px 8px", display: "flex", flexDirection: "column", gap: 12, overflow: "auto" }}
        >
          <div data-tauri-drag-region style={{ display: "flex", alignItems: "center", height: "max(var(--strip) - 40px, 0px)", flex: "none", paddingLeft: 10 }}><Lights margin={0} /></div>
          <label className="well" style={{ display: "flex", alignItems: "center", gap: 7, height: 30, flex: "none", padding: "0 10px", borderRadius: 15 }}>
            <Icon of="FIND" />
            <input ref={search} type="text" aria-label="Search settings" placeholder="Search" spellCheck={false} value={text} onChange={(event) => setText(event.target.value)} />
          </label>
          <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
            {pages.map((it) => {
              const isOn = !isSearch && it === page;
              return (
                <button
                  key={it.id} type="button" className={`row pg ${isOn ? "on" : ""}`} aria-current={isOn ? "page" : undefined}
                  style={{ marginTop: it.id === "models" ? 12 : 0 }} onClick={() => go(it.id)}
                >
                  <span className="tile">{it.logo ? <Logo provider={it.logo} size={17} /> : <Ui of={it.icon} size={17} />}</span>
                  <span className="cut">{it.name}</span>
                </button>
              );
            })}
          </div>
          {settings.spaces.length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              <h3 className="mh">Projects</h3>
              {settings.spaces.map((it) => {
                const isOn = !isSearch && it.root === root;
                return (
                  <button
                    key={it.root} type="button" className={`row pg wsp ${isOn ? "on" : ""}`} aria-current={isOn ? "page" : undefined}
                    onClick={() => go(WORKSPACE + it.root)}
                  >
                    <span className="tile wst"><SpaceIcon icon={it.icon ?? null} color={it.color ?? null} size={17} /></span>
                    <span className="cut">{it.name}</span>
                  </button>
                );
              })}
            </div>
          )}
        </nav>
        <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
          <header data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 12, height: 56, flex: "none", padding: "0 26px" }}>
            {!isSearch && (provider ?? browsed) !== null && (
              <button type="button" className="ib" aria-label="Back" title="Back" style={{ margin: "0 -4px 0 -8px" }} onClick={() => go(browsed === null ? "providers" : "browser")}><Icon of="BACK" /></button>
            )}
            <h2 data-tauri-drag-region style={{ margin: 0, fontSize: 18, fontWeight: 650 }}>
              {isSearch ? "Results" : page === null ? settings.spaces.find((it) => it.root === root)?.name ?? "Project" : browsed !== null ? calledAt(settings, browsed) : provider === null ? page.name : titleOf(settings, provider)}
            </h2>
            {!isSearch && page?.act && page.id === at && <button type="button" className="ch lt" style={{ marginLeft: "auto" }} onClick={page.act.run}>{page.act.name}</button>}
            {close && <button type="button" className="ib" aria-label="Close" title="Close  esc" style={{ margin: !isSearch && page?.act ? "0 -8px 0 0" : "0 -8px 0 auto" }} onClick={close}><Icon of="X" /></button>}
          </header>
          <div ref={body} className="sets scroll">
            <PanelOf value={settings.host.panel ?? null}>
            {problem && (
              <div className="notice" role="alert" style={{ margin: 0 }}>
                <span className="told"><b>{problem.message}</b>{problem.hint && <span className="hint" style={{ gridColumn: "1 / -1" }}>{problem.hint}</span>}</span>
                <button type="button" className="tx" onClick={() => void (server.state.is === "failed" ? server.start() : settings.read())}>Try again</button>
              </div>
            )}
            {isWaiting ? <Skeleton isFirst /> : isSearch ? (
              <>
                {hasTheme && <Themes at={look.theme} set={(theme) => looks.set({ theme })} />}
                <Groups groups={found(pages, text)} go={go} {...(hasTheme ? {} : { none: "No setting matches." })} />
              </>
            )
            : provider !== null ? <Provider key={provider} settings={settings} name={provider} leave={() => go("providers")} />
            : browsed !== null ? (
              profiles!.of(browsed) ? <Groups key={at} groups={browserOf(settings, browsed, () => setClears(true))} go={go} /> : <Skeleton />
            )
            : page === null ? <Workspace key={at} settings={settings} root={root!} />
            : page.id === "github" ? <GitHubPage settings={settings} />
            : settings.isRead || page.id === "look" ? (
              <>
                {page.id === "look" && <Themes at={look.theme} set={(theme) => looks.set({ theme })} />}
                <Groups key={page.id} groups={page.groups} go={go} />
                {page.foot && <p className="p2" style={{ margin: "-8px 14px 0" }}>{page.foot}</p>}
              </>
            ) : null}
            </PanelOf>
          </div>
        </div>
      </div>
      <WidgetDialogs widgets={settings.widgets} />
      {clears && browsed !== null && profiles!.of(browsed) && (
        <ClearBrowser profiles={profiles!} of={profiles!.of(browsed)!} name={calledAt(settings, browsed)} close={() => setClears(false)} />
      )}
    </div>
  );
}

/** How often what the browser holds is read while somebody looks at it, in milliseconds. */
const BROWSED_AGAIN = 10_000;

const calledAt = (settings: Settings, root: string) => settings.spaces.find((it) => it.root === root)?.name ?? spelled(nameOf(root));

/** The shape of a page until Servo has said what is set. It only comes when that takes a moment, but the window opens with it. */
function Skeleton({ isFirst = false }: { isFirst?: boolean }) {
  return (
    <Coming label="Loading" className={isFirst ? "skel first" : "skel"}>
      {[[150], [190, 130], [120, 170, 140]].map((rows, n) => (
        <section key={n}>
          <h3><Bar w={84} /></h3>
          <div className="card2">
            {rows.map((width) => <div key={width} className="srow"><Bar w={width} /><span style={{ marginLeft: "auto" }}><Bar w={96} /></span></div>)}
          </div>
        </section>
      ))}
    </Coming>
  );
}

function titleOf(settings: Settings, provider: string) {
  if (!provider) return "Add a provider";
  return settings.called(provider);
}

function Groups({ groups, go, none }: { groups: Group[]; go: (page: string) => void; none?: string }) {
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
const PanelOf = createContext<PanelHost | null>(null);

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
  return (
    <div className="srow" role="group" aria-label={row.label}>
      {row.provider && <span className="tile"><Logo provider={row.provider} size={19} /></span>}
      {row.space && <SpaceIcon icon={row.space.icon ?? null} color={row.space.color ?? null} size={17} />}
      {row.icon && <Ui of={row.icon} size={17} color={row.isWarning ? "var(--need)" : "var(--dim)"} />}
      <span style={{ flex: 1, minWidth: 0 }}>
        <span className={`lb ${row.isCode ? "cd" : ""}`}>{row.label}</span>
        {row.help && <span className="hp">{row.help}</span>}
        {row.more && <span className="hp">{row.more.text}{row.more.warns && <span style={{ color: "var(--need)" }}>{row.more.warns}</span>}</span>}
        {row.warn && <span className="wrn">{row.warn}</span>}
        {row.bad && <span className="hp bd" role="alert">{row.bad}</span>}
      </span>
      {row.text && <span style={{ color: row.isTextBad ? "var(--bad)" : "var(--dim)", whiteSpace: "nowrap", fontVariantNumeric: "tabular-nums" }}>{row.text}</span>}
      {control && <Changer control={control} label={row.label} isFixed={row.isFixed === true} />}
      {act && <button type="button" className="ch lt" aria-label={`${act.name} ${row.label}`} onClick={() => ("go" in act ? go(act.go) : act.run())}>{act.name}</button>}
      {row.flip && <Changer control={{ is: "switch", ...row.flip }} label={row.label} isFixed={false} />}
      {row.remove && <button type="button" className="ib" aria-label={`Remove ${row.label}`} title="Remove" onClick={row.remove}><Icon of="X" /></button>}
    </div>
  );
}

function Changer({ control, label, isFixed }: { control: Control; label: string; isFixed: boolean }) {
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
    case "range":
      return (
        <span className="slide">
          <input
            type="range" min={control.from} max={control.to} value={control.at} aria-label={label} disabled={isFixed}
            style={{ ["--at" as string]: (control.at - control.from) / (control.to - control.from) }}
            onChange={(event) => control.set(Number(event.target.value))}
          />
          <span>{Math.round(control.at)}%</span>
        </span>
      );
    case "key": return null;
    case "number": return <NumberField {...{ control, label, isFixed }} />;
    case "menu": return <Menu {...{ control, label, isFixed }} />;
  }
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

type Theme = "system" | "light" | "dark";
const THEMES = [["system", "System"], ["light", "Light"], ["dark", "Dark"]] as const;

const TINY_ROWS = [["--need", "62%"], ["--accent", "48%"], ["--blue", "70%"], ["--kn", "40%"]] as const;

/** The app's window, small, in its own colors. */
const Tiny = ({ isLight }: { isLight: boolean }) => (
  <span className={`sv tiny ${isLight ? "light" : ""}`}>
    <span className="tside">
      <span className="tl3"><i /><i /><i /></span>
      {TINY_ROWS.map(([color, width], n) => (
        <span key={color} className={`trow ${n === 1 ? "on" : ""}`}><i style={{ background: `var(${color})` }} /><b style={{ width }} /></span>
      ))}
    </span>
    <span className="tmain">
      <b className="tme" /><b style={{ width: "88%" }} /><b style={{ width: "94%" }} /><b style={{ width: "52%" }} />
      <span className="tfield"><b /><i /></span>
    </span>
  </span>
);

/** The themes are pictures and no row, so the search asks for them by these. */
const THEME_WORDS = `appearance theme ${THEMES.map(([, name]) => name).join(" ")} mode`.toLowerCase();
const Themes = ({ at, set }: { at: string; set: (theme: Theme) => void }) => (
  <section>
    <h3>Theme</h3>
    <div className="card2 themes" role="group" aria-label="Theme">
      {THEMES.map(([id, name]) => (
        <button key={id} type="button" className={`theme ${id === at ? "on" : ""}`} aria-pressed={id === at} onClick={() => set(id)}>
          <span className="shot1" aria-hidden>
            <Tiny isLight={id !== "dark"} />
            {id === "system" && <span className="half2"><Tiny isLight={false} /></span>}
          </span>
          <span className="tname">{name}</span>
        </button>
      ))}
    </div>
  </section>
);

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

/** One provider: its key, and taking it out. */
function Provider({ settings, name, leave }: { settings: Settings; name: string; leave: () => void }) {
  const [asks, setAsks] = useState(false);
  return (
    <>
      <section style={{ gap: 0 }}>
        <ProviderForm
          server={settings.server} {...(name ? { provider: name } : {})}
          done={(saved) => { if (saved) settings.providerSaved(); leave(); }}
        />
      </section>
      {name && (
        <div className="card2">
          <div className="srow">
            <span style={{ flex: 1, minWidth: 0 }}>
              <span className="lb">{asks ? "Remove it from Servo?" : "Remove this provider"}</span>
              <span className="hp">{asks ? "Sessions that use its models can’t go on with them. A key that Servo keeps for it is deleted" : "Its sessions stay"}</span>
            </span>
            {asks ? (
              <>
                <button type="button" className="ch lt" autoFocus onClick={() => setAsks(false)}>Cancel</button>
                <button type="button" className="ch lt" style={{ color: "var(--bad)" }} onClick={() => { settings.removeProvider(name); leave(); }}>Remove</button>
              </>
            ) : <button type="button" className="ch lt" onClick={() => setAsks(true)}>Remove…</button>}
          </div>
        </div>
      )}
    </>
  );
}
