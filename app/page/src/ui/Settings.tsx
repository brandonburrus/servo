import { type CSSProperties, type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Looks, rootOf } from "../model/look";
import { type Adding, type Choice, type Control, type Group, type Listed, PAGES, type PageId, type Row, found, pagesOf } from "../model/pages";
import type { Settings } from "../model/settings";
import { useStore } from "../model/store";
import { useLight } from "./App";
import { Icon, Line, Logo, SpaceIcon, Ui } from "./icons";
import { ProviderForm } from "./ProviderForm";
import { Lights } from "./Sidebar";
import { Workspace } from "./Workspace";

const isPage = (name: string): name is PageId => (PAGES as readonly string[]).includes(name);
const WORKSPACE = "workspace/";
/** A page that can be asked for, or the first. */
const known = (name: string) => (isPage(name) || name.startsWith("provider/") || name.startsWith(WORKSPACE) ? name : "general");

/** The window for the settings: its pages at the left, and the one that is chosen beside them. */
export function SettingsWindow({ settings, looks, first }: { settings: Settings; looks: Looks; first: string }) {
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
    });
  }, [settings]);
  useLayoutEffect(() => {
    body.current?.scrollTo(0, 0);
  }, [at, text]);
  useEffect(() => {
    // It reads every session, so only once somebody looks.
    if (at === "budgets" && server.state.is === "ready" && !settings.usage) settings.readUsage();
  }, [at, server.state.is, settings]);

  const pages = pagesOf(settings, look, (change) => looks.set(change));
  const isSearch = text.trim() !== "";
  const provider = at.startsWith("provider/") ? at.slice("provider/".length) : null;
  const root = at.startsWith(WORKSPACE) ? at.slice(WORKSPACE.length) : null;
  const page = root === null ? pages.find((it) => it.id === (provider === null ? at : "providers"))! : null;
  const looked = rootOf(look, isLight);
  const problem = server.state.is === "failed" ? server.state.problem : settings.problem;

  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape" && text) setText("");
    else if (event.key === "f" && event.metaKey) search.current?.select();
    else return;
    event.preventDefault();
  };
  return (
    <div className={looked.className} style={looked.style as CSSProperties} onKeyDown={keys}>
      <div className="setw whole">
        <nav
          className="glass scroll" aria-label="Settings pages"
          style={{ margin: "8px 0 8px 8px", width: 212, flex: "none", boxSizing: "border-box", borderRadius: 16, padding: "12px 8px", display: "flex", flexDirection: "column", gap: 12, overflow: "auto" }}
        >
          <div data-tauri-drag-region style={{ display: "flex", alignItems: "center", height: 20, paddingLeft: 10 }}><Lights margin={0} /></div>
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
                  <span className="tile"><Ui of={it.icon} size={17} /></span>
                  <span className="cut">{it.name}</span>
                </button>
              );
            })}
          </div>
          {settings.spaces.length > 0 && (
            <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              <h3 className="mh">Workspaces</h3>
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
          <header data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 12, height: 60, flex: "none", padding: "0 26px" }}>
            {!isSearch && provider !== null && (
              <button type="button" className="ib" aria-label="Back" title="Back" style={{ margin: "0 -4px 0 -8px" }} onClick={() => go("providers")}><Icon of="BACK" /></button>
            )}
            <h2 data-tauri-drag-region style={{ margin: 0, fontSize: 18, fontWeight: 650 }}>
              {isSearch ? "Results" : page === null ? settings.spaces.find((it) => it.root === root)?.name ?? "Workspace" : provider === null ? page.name : titleOf(settings, provider)}
            </h2>
          </header>
          <div ref={body} className="sets scroll">
            {problem && (
              <div className="notice" role="alert" style={{ margin: 0 }}>
                <span className="told"><b>{problem.message}</b>{problem.hint && <span className="hint" style={{ gridColumn: "1 / -1" }}>{problem.hint}</span>}</span>
                <button type="button" className="tx" onClick={() => void (server.state.is === "failed" ? server.start() : settings.read())}>Try again</button>
              </div>
            )}
            {isSearch ? <Groups groups={found(pages, text)} go={go} none="No setting matches." />
            : provider !== null ? <Provider key={provider} settings={settings} name={provider} leave={() => go("providers")} />
            : page === null ? <Workspace key={at} settings={settings} root={root!} />
            : settings.isRead || page.id === "look" ? (
              <>
                {page.id === "look" && <Themes at={look.theme} set={(theme) => looks.set({ theme })} />}
                <Groups key={page.id} groups={page.groups} go={go} />
              </>
            ) : null}
          </div>
        </div>
      </div>
    </div>
  );
}

function titleOf(settings: Settings, provider: string) {
  if (!provider) return "Add a provider";
  return settings.providers?.find((it) => it.name === provider)?.title ?? provider;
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
    </section>
  ));
}

function Setting({ row, go }: { row: Row; go: (page: string) => void }) {
  const { act, control } = row;
  return (
    <div className="srow" role="group" aria-label={row.label}>
      {row.provider && <span className="tile"><Logo provider={row.provider} size={19} /></span>}
      <span style={{ flex: 1, minWidth: 0 }}>
        <span className={`lb ${row.isCode ? "cd" : ""}`}>{row.label}</span>
        {row.help && <span className="hp">{row.help}</span>}
        {row.bad && <span className="hp bd" role="alert">{row.bad}</span>}
      </span>
      {row.text && <span style={{ color: row.isTextBad ? "var(--bad)" : "var(--dim)", whiteSpace: "nowrap", fontVariantNumeric: "tabular-nums" }}>{row.text}</span>}
      {control && <Changer control={control} label={row.label} isFixed={row.isFixed === true} />}
      {act && <button type="button" className="ch lt" aria-label={`${act.name} ${row.label}`} onClick={() => ("go" in act ? go(act.go) : act.run())}>{act.name}</button>}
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
        <span className="well segs" role="group" aria-label={label}>
          {control.choices.map((it) => (
            <button
              key={it.id} type="button" className={`sg ${it.id === control.at ? "on" : ""}`} aria-pressed={it.id === control.at}
              disabled={isFixed} onClick={() => it.id !== control.at && control.set(it.id)}
            >
              {it.name}
            </button>
          ))}
        </span>
      );
    case "range":
      return (
        <input
          type="range" min={control.from} max={control.to} value={control.at} aria-label={label} style={{ width: 190 }}
          disabled={isFixed} onChange={(event) => control.set(Number(event.target.value))}
        />
      );
    case "menu": return <Menu {...{ control, label, isFixed }} />;
  }
}

/** What stays free between a menu, its button, and the edge of the window. */
const AWAY = 4;
const EDGE = 10;

function Menu({ control, label, isFixed }: { control: Listed; label: string; isFixed: boolean }) {
  const [spot, setSpot] = useState<{ isBelow: boolean; style: CSSProperties } | null>(null);
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const now = control.choices.find((it) => it.id === control.at);
  const isOpen = spot !== null;
  const close = () => {
    setSpot(null);
    button.current?.focus();
  };
  const open = () => {
    const it = button.current!.getBoundingClientRect();
    const below = innerHeight - it.bottom - AWAY - EDGE;
    const above = it.top - AWAY - EDGE;
    const isBelow = Math.min(list.current!.scrollHeight, 360) <= below || below > above;
    setSpot({
      isBelow,
      style: {
        right: innerWidth - it.right, ["--room" as string]: `${Math.min(isBelow ? below : above, 360)}px`,
        ...(isBelow ? { top: it.bottom + AWAY } : { bottom: innerHeight - it.top + AWAY }),
      },
    });
  };
  useLayoutEffect(() => {
    if (!isOpen) return;
    const at = list.current!.querySelector<HTMLElement>('[aria-pressed="true"]') ?? list.current!.querySelector("button");
    at?.scrollIntoView({ block: "center" });
    at?.focus({ preventScroll: true });
    const shut = () => setSpot(null);
    window.addEventListener("resize", shut);
    return () => window.removeEventListener("resize", shut);
  }, [isOpen]);
  const keys = (event: KeyboardEvent) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (event.key === "Escape") close();
    else if (by) {
      const all = [...list.current!.querySelectorAll("button")];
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
        inert={!isOpen} style={{ width: 220, zIndex: 9, ...spot?.style }} onKeyDown={keys}
      >
        <div ref={list} className="opts scroll">
          {control.choices.map((it) => <Option key={it.id} it={it} isOn={it.id === control.at} pick={() => { close(); if (it.id !== control.at) control.set(it.id); }} />)}
        </div>
      </div>
    </span>
  );
}

const Option = ({ it, isOn, pick }: { it: Choice; isOn: boolean; pick: () => void }) => (
  <>
    {it.head && <span className="fhd">{it.head}</span>}
    <button type="button" className="opt" aria-pressed={isOn} style={{ fontFamily: it.face }} onClick={pick}>
      <span style={{ width: 14, flex: "none", display: "flex" }}>{isOn && <Icon of="TICK" />}</span>
      {it.provider && <Logo provider={it.provider} size={15} />}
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

const DARK = { ground: "#17151c", side: "#292532", ink: "#8b8693", dot: "#49c0b6" };
const THEMES = [
  ["system", "System", { ...DARK, ground: "linear-gradient(90deg,#17151c 50%,#fffcf4 50%)" }],
  ["dark", "Dark", DARK],
  ["light", "Light", { ground: "#fffcf4", side: "#f3ebd8", ink: "#b8b09c", dot: "#049a8b" }],
] as const;

const Themes = ({ at, set }: { at: string; set: (theme: (typeof THEMES)[number][0]) => void }) => (
  <div role="group" aria-label="Theme" style={{ display: "grid", gridTemplateColumns: "repeat(3,minmax(0,1fr))", gap: 14, padding: "3px 3px 0" }}>
    {THEMES.map(([id, name, { ground, side, ink, dot }]) => (
      <button key={id} type="button" className={`look ${id === at ? "on" : ""}`} aria-pressed={id === at} onClick={() => set(id)}>
        <span className="mini" aria-hidden style={{ background: ground }}>
          <i style={{ left: "6%", top: "9%", width: "24%", height: "82%", background: side }} />
          <i style={{ left: "36%", top: "22%", width: "40%", height: "8%", background: ink }} />
          <i style={{ left: "36%", top: "38%", width: "52%", height: "8%", background: ink }} />
          <i style={{ left: "36%", top: "72%", width: "56%", height: "16%", background: side }} />
          <i style={{ left: "84%", top: "75%", width: "6%", height: "10%", background: dot }} />
        </span>
        <span>{name}</span>
      </button>
    ))}
  </div>
);

/** A reply and a line of code, as the chosen fonts draw them. */
const Sample = () => (
  <div className="fsm" role="img" aria-label="How it looks">
    <p className="p">The limiter goes right after <code>auth.rs</code>. Each key gets its own bucket.</p>
    <div className="ln">
      <span>
        <span className="kk">pub fn</span> <span className="kf">take</span>(&amp;self, <span className="kv">key</span>: <span className="kt">ApiKey</span>) -&gt; <span className="kt">Result</span>&lt;(), <span className="kt">Duration</span>&gt;
      </span>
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
