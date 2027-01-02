import { type CSSProperties, type KeyboardEvent, useEffect, useLayoutEffect, useRef, useState } from "react";
import { type Look, type Looks, rootOf } from "../model/look";
import { BROWSER_OF, PAGES, type PageId, browserOf, found, pagesOf } from "../model/pages";
import { backOf, homeOf, limitOf, partIn } from "../model/own-pages";
import type { Settings } from "../model/settings";
import { freshened } from "../model/themes";
import { spelled } from "../model/seen";
import { nameOf } from "../model/sidebar";
import { useStore } from "../model/store";
import { Bar, Coming } from "./Coming";
import { useLight } from "./light";
import { ClearBrowser } from "./ClearBrowser";
import { Details, titleOf as titleOfPart } from "./Details";
import { Removing } from "./Forms";
import { GitHubPage } from "./GitHub";
import { Icon, Logo, SpaceIcon, Ui } from "./icons";
import { ProviderForm } from "./ProviderForm";
import { Groups, PanelOf } from "./SettingRows";
import { Space, TrimDialog } from "./Space";
import { Lights } from "./Lights";
import { WindowButtons } from "./WindowButtons";
import { WidgetDialogs } from "./WidgetDialogs";
import { Workspace } from "./Workspace";
import { useZoomKey } from "./zoom";
import { isCommand } from "../model/system";

const isPage = (name: string): name is PageId => (PAGES as readonly string[]).includes(name);
const WORKSPACE = "workspace/";
/** A page that can be asked for, or the first. */
const known = (name: string) => (isPage(name) || name.startsWith("provider/") || name.startsWith(BROWSER_OF) || name.startsWith(WORKSPACE) || partIn(name) ? name : "general");

/**
 * The settings in the window that the app has ready for them. It opens with what is there, which the first time is the
 * shape of the page. When it is closed they go back to their start, and forget what was typed into a form.
 */
export function KeptSettings({ settings, looks, first }: { settings: Settings; looks: Looks; first: string }) {
  const [at, setAt] = useState({ page: first, turn: 0 });
  useEffect(() => {
    settings.host.opens!((page) => {
      if (page !== null) settings.begins();
      if (page !== "") setAt(({ turn }) => ({ page: page ?? "", turn: turn + 1 }));
    });
  }, [settings]);
  return <SettingsWindow key={at.turn} settings={settings} looks={looks} first={at.page} />;
}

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
    settings.hears((name) => {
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
  useEffect(() => {
    if (at === "storage" && server.state.is === "ready") void settings.stored.read();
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

  useEffect(() => {
    const themes = settings.themes.all && freshened(looks.now.themes, settings.themes.all);
    if (themes) looks.set({ themes });
  }, [settings.themes.all]);
  const pages = pagesOf(settings, look, (change) => looks.set(change));
  const isSearch = text.trim() !== "";
  const hasTheme = isSearch && THEME_WORDS.includes(text.trim().toLowerCase());
  const provider = at.startsWith("provider/") ? at.slice("provider/".length) : null;
  const root = at.startsWith(WORKSPACE) ? at.slice(WORKSPACE.length) : null;
  const part = partIn(at);
  // One of a project stands under the project.
  const under = root ?? part?.root ?? null;
  const page = under === null ? pages.find((it) => it.id === (part ? homeOf(part) : provider !== null ? "providers" : browsed !== null ? "browser" : at)) ?? pages[0]! : null;
  const looked = rootOf(look, isLight);
  const problem = server.state.is === "failed" ? server.state.problem : settings.problem;
  // How the app looks is known before anything is drawn.
  const isWaiting = !settings.isRead && !problem && (isSearch || page?.id !== "look");

  const keys = (event: KeyboardEvent) => {
    if (event.key === "Escape" && text) setText("");
    else if (event.key === "f" && isCommand(event)) search.current?.select();
    else return;
    event.preventDefault();
  };
  return (
    <div className={looked.className} style={looked.style as CSSProperties} onKeyDown={keys}>
      <div className="win" style={{ position: "absolute", inset: 0 }}><div className="base" aria-hidden style={{ position: "absolute", inset: 0 }} /></div>
      <WindowButtons host={settings.host} />
      <div className="setw whole">
        <nav
          className="glass" aria-label="Settings pages"
          style={{ margin: "8px 0 8px 8px", width: 212, flex: "none", boxSizing: "border-box", borderRadius: "var(--corner)", padding: "12px 8px", display: "flex", flexDirection: "column", gap: 12, overflow: "hidden" }}
        >
          <div data-tauri-drag-region style={{ display: "flex", alignItems: "center", height: "max(var(--strip) - 40px, 0px)", flex: "none", paddingLeft: 10 }}><Lights margin={0} /></div>
          <label className="well" style={{ display: "flex", alignItems: "center", gap: 7, height: 30, flex: "none", padding: "0 10px", borderRadius: 15 }}>
            <Icon of="FIND" />
            <input ref={search} type="text" aria-label="Search settings" placeholder="Search" spellCheck={false} value={text} onChange={(event) => setText(event.target.value)} />
          </label>
          {/* Only the list scrolls: the buttons of the window stand above it. */}
          <div className="setn scroll">
            <div style={{ display: "flex", flexDirection: "column", gap: 1 }}>
              {pages.map((it) => {
                const isOn = !isSearch && it === page;
                return (
                  <button
                    key={it.id} type="button" className={`row pg ${isOn ? "on" : ""}`} aria-current={isOn ? "page" : undefined}
                    style={{ marginTop: it.isApart ? 12 : 0 }} onClick={() => go(it.id)}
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
                  const isOn = !isSearch && it.root === under;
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
          </div>
        </nav>
        <div style={{ flex: 1, minWidth: 0, display: "flex", flexDirection: "column" }}>
          <header data-tauri-drag-region style={{ display: "flex", alignItems: "center", gap: 12, height: 56, flex: "none", padding: "0 calc(26px + var(--ends)) 0 26px" }}>
            {!isSearch && (part ?? provider ?? browsed) !== null && (
              <button type="button" className="ib" aria-label="Back" title="Back" style={{ margin: "0 -4px 0 -8px" }} onClick={() => go(part ? backOf(part) : browsed === null ? "providers" : "browser")}><Icon of="BACK" /></button>
            )}
            <h2 data-tauri-drag-region style={{ margin: 0, fontSize: 18, fontWeight: 650 }}>
              {isSearch ? "Results" : part ? titleOfPart(part) : page === null ? settings.spaces.find((it) => it.root === root)?.name ?? "Project" : browsed !== null ? calledAt(settings, browsed) : provider === null ? page.name : titleOf(settings, provider)}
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
                {hasTheme && <Themes at={look.theme} themes={look.themes} set={(theme) => looks.set({ theme })} />}
                <Groups groups={found(pages, text)} go={go} {...(hasTheme ? {} : { none: "No setting matches." })} />
              </>
            )
            : part ? <Details key={at} settings={settings} part={part} go={go} />
            : provider !== null ? <Provider key={provider} settings={settings} name={provider} leave={() => go("providers")} />
            : browsed !== null ? (
              profiles!.of(browsed) ? <Groups key={at} groups={browserOf(settings, browsed, () => setClears(true))} go={go} /> : <Skeleton />
            )
            : page === null ? <Workspace key={at} settings={settings} root={root!} go={go} />
            : page.id === "github" ? <GitHubPage settings={settings} />
            : settings.isRead || page.id === "look" ? (
              <>
                {page.id === "look" && <Themes at={look.theme} themes={look.themes} set={(theme) => looks.set({ theme })} />}
                {page.id === "storage" && <Space stored={settings.stored} limit={limitOf(settings)} />}
                <Groups key={page.id} groups={page.groups} go={go} />
                {page.foot && <p className="p2" style={{ margin: "-8px 14px 0" }}>{page.foot}</p>}
              </>
            ) : null}
            </PanelOf>
          </div>
        </div>
      </div>
      <WidgetDialogs widgets={settings.widgets} />
      <TrimDialog stored={settings.stored} />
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

type Theme = "system" | "light" | "dark";
const THEMES = [["system", "System"], ["light", "Light"], ["dark", "Dark"]] as const;

const TINY_ROWS = [["--need", "62%"], ["--accent", "48%"], ["--blue", "70%"], ["--kn", "40%"]] as const;

/** The app's window, small, in its own colors. */
const Tiny = ({ isLight, themes }: { isLight: boolean; themes: Look["themes"] }) => (
  <span className={`sv tiny ${isLight ? "light" : ""} ${themes?.[isLight ? "light" : "dark"] ? "themed" : ""}`} style={themes?.[isLight ? "light" : "dark"]?.colors as CSSProperties}>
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
const Themes = ({ at, themes, set }: { at: string; themes: Look["themes"]; set: (theme: Theme) => void }) => (
  <section>
    <h3>Theme</h3>
    <div className="card2 themes" role="group" aria-label="Theme">
      {THEMES.map(([id, name]) => (
        <button key={id} type="button" className={`theme ${id === at ? "on" : ""}`} aria-pressed={id === at} onClick={() => set(id)}>
          <span className="shot1" aria-hidden>
            <Tiny isLight={id !== "dark"} themes={themes} />
            {id === "system" && <span className="half2"><Tiny isLight={false} themes={themes} /></span>}
          </span>
          <span className="tname">{name}</span>
        </button>
      ))}
    </div>
  </section>
);

/** One provider: its key, and taking it out. */
function Provider({ settings, name, leave }: { settings: Settings; name: string; leave: () => void }) {
  return (
    <>
      <section style={{ gap: 0 }}>
        <ProviderForm
          server={settings.server} {...(name ? { provider: name } : {})}
          done={(saved) => { if (saved) settings.providerSaved(); leave(); }}
        />
      </section>
      {name && (
        <Removing
          label="Remove this provider" help="Its sessions stay" asks="Remove it from Servo?"
          says="Sessions that use its models can’t go on with them. A key that Servo keeps for it is deleted"
          run={() => { settings.removeProvider(name); leave(); }}
        />
      )}
    </>
  );
}
