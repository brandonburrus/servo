import { useEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { OwnApp } from "../model/host";
import { hint, withHint } from "../model/keys";
import { type Run, SHARED, type Script, fresh, spokenAddress } from "../model/launch";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import type { Terminal } from "../model/terminals";
import { useBelow } from "./below";
import { ComingRows } from "./Coming";
import { Dialog } from "./Dialog";
import { Icon, Line, Ui } from "./icons";
import { useMenuKeys } from "./RowMenu";
import { Segments } from "./Segments";
import "../design/launch.css";

const PLAY = "M5 3.2v9.6a.6.6 0 0 0 .92.5l7.4-4.8a.6.6 0 0 0 0-1L5.92 2.7A.6.6 0 0 0 5 3.2Z";
const SQUARE = "M5.2 4.2h5.6a1 1 0 0 1 1 1v5.6a1 1 0 0 1-1 1H5.2a1 1 0 0 1-1-1V5.2a1 1 0 0 1 1-1Z";
const Play = ({ size = 15 }: { size?: number }) => <Line d={PLAY} size={size} />;
const Square = ({ size = 15 }: { size?: number }) => <Line d={SQUARE} size={size} />;
const AppIcon = ({ of, size = 18 }: { of: OwnApp; size?: number }) =>
  of.icon ? <img src={of.icon} alt="" width={size} height={size} /> : <Ui of="app-window" size={size - 3} color="var(--dim)" />;
/** All of what runs, and where, which its file can change after the owner last saw it. */
const told = ({ command, folder }: Script) => (folder ? `${command}\nIn ${folder}` : command);
/** So many scripts are seen at once, and need no field that finds one. */
const AT_ONCE = 8;

/** The button that runs or stops a script of the project, and the one with all of them. */
export function LaunchButtons({ at }: { at: Conversation }) {
  const it = useStore(at.launch);
  useStore(it.launcher);
  const more = useRef<HTMLButtonElement>(null);
  const script = it.chosen;
  const isLive = !!script && it.isLive(script.id);
  const isOpen = it.open === "scripts";
  const name = script ? it.verb : "Run a script";
  return (
    <>
      <span className="glass cap grp lnch">
        <button type="button" className={`ib ${isLive ? "live" : ""}`} aria-label={name} title={[withHint(name, "run-script"), ...(script && !isLive ? [told(script)] : [])].join("\n")} onClick={() => it.press()}>
          {isLive ? <Square /> : <Play />}
        </button>
        <button ref={more} type="button" className="ib dn" aria-label="Scripts" title="Scripts" aria-haspopup="menu" aria-expanded={isOpen} onClick={() => it.shows(isOpen ? null : "scripts")}><Icon of="DOWN" /></button>
      </span>
      {isOpen && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={() => it.shows(null)} />}
      <Menu isOn={isOpen} name="Scripts" button={() => more.current} close={() => it.shows(null)}><Scripts at={at} /></Menu>
      {it.dialog && <OneScript key={it.dialog.id} at={at} first={it.dialog} />}
    </>
  );
}

function Menu({ isOn, name, button, close, children }: { isOn: boolean; name: string; button: () => Element | null; close: () => void; children: React.ReactNode }) {
  const keys = useMenuKeys<HTMLDivElement>(isOn);
  useBelow(isOn, button, keys.ref);
  return (
    <div
      {...keys} className={`glass pop tr lmenu ${isOn ? "on" : ""}`} role="menu" aria-label={name} inert={!isOn}
      style={{ position: "absolute", top: 0, left: 0, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 4, outline: "none" }}
      onKeyDown={(event) => {
        if (event.key === "Escape") { event.stopPropagation(); close(); }
        else if (event.key === "/" && !(event.target instanceof HTMLInputElement)) { event.preventDefault(); keys.ref.current?.querySelector("input")?.focus(); }
        else keys.onKeyDown(event);
      }}
    >{children}</div>
  );
}

function Scripts({ at }: { at: Conversation }) {
  const it = useStore(at.launch);
  const [sought, setSought] = useState("");
  useEffect(() => { if (it.open !== "scripts") setSought(""); }, [it.open]);
  const has = (one: Script) => `${one.name} ${one.does} ${one.from ?? ""}`.toLowerCase().includes(sought.trim().toLowerCase());
  const row = (one: Script, isPin = false) => {
    const run = it.runs.get(one.id);
    const isLive = run?.isLive ?? false;
    const says = run?.is === "running" ? (run.address ? spokenAddress(run.address) : "Running") : run?.is === "starting" ? "Starting" : run?.is === "failed" ? "Failed" : null;
    return (
      <div key={one.id} className={`lscr ${isLive ? "lrun" : ""}`}>
        <button type="button" className="opt" role="menuitem" title={told(one)} onClick={() => (isLive || run?.is === "failed" ? it.log(one.id) : it.start(one))}>
          <span className="lic">{isLive ? <span role="img" aria-label="Running" style={{ color: "var(--ok)", display: "flex" }}><Play /></span> : run?.is === "failed" ? <span style={{ color: "var(--bad)", display: "flex" }}><Icon of="CROSS" /></span> : <Play />}</span>
          <span className="cut lnm">{one.name}</span>
          {says ? <span className="v lsr cut">{says}</span> : isPin && one.from ? <span className="v lsr cut">{one.from}</span> : <code className="v lsr cut">{one.does}</code>}
        </button>
        <span className="lact">
          {isLive && <button type="button" className="ib sm lstop" aria-label={`Stop ${one.name}`} title="Stop" onClick={() => it.stop(one.id)}><Square size={14} /></button>}
          {isLive && run?.address && <button type="button" className="ib sm" aria-label={`Open the page of ${one.name}`} title="Open the page" onClick={() => it.page(one.id)}><Ui of="globe" size={14} /></button>}
          {!one.from && !isLive && <button type="button" className="ib sm" aria-label={`Edit ${one.name}`} title="Edit" onClick={() => it.asks(one)}><Ui of="pencil" size={14} /></button>}
          <button type="button" className="ib sm" aria-label={`${isPin ? "Unpin" : "Pin"} ${one.name}`} title={isPin ? "Unpin" : "Pin to the top"} onClick={() => it.pin(one.id)}><Ui of={isPin ? "pin-off" : "pin"} size={14} /></button>
        </span>
      </div>
    );
  };
  const { scripts, pins } = it;
  const pinned = pins.flatMap((id) => scripts.filter((one) => one.id === id)).filter(has);
  const rest = scripts.filter((one) => !pins.includes(one.id) && has(one));
  const files = [...new Set(rest.map((one) => one.from))].sort((a, b) => Number(!b) - Number(!a));
  return (
    <>
      {scripts.length > AT_ONCE && <label className="lfind"><Icon of="FIND" /><input type="text" placeholder="Find a script" aria-label="Find a script" value={sought} spellCheck={false} onChange={(event) => setSought(event.target.value)} /></label>}
      <div className="llist">
        {pinned.length > 0 && <div><h3 className="mh">Pinned</h3>{pinned.map((one) => row(one, true))}</div>}
        {files.map((from) => <div key={from ?? ""}><h3 className="mh">{from ?? "Added here"}</h3>{rest.filter((one) => one.from === from).map((one) => row(one))}</div>)}
        {!it.isRead ? <ComingRows label="Looking for scripts" as="opt" icon={15} rows={[90, 130, 70]} />
        : it.problem ? <p className="lsay">{it.problem.message}</p>
        : !scripts.length ? <p className="lsay">This project has no scripts that Servo knows, such as those in a package.json, a Makefile or a Taskfile.</p> : !pinned.length && !rest.length && <p className="lsay">No script has “{sought}”.</p>}
      </div>
      <div className="sepl" />
      <button type="button" className="opt" role="menuitem" onClick={() => it.asks(fresh())}><span className="lic"><Icon of="PLUS" /></span>Add a script…</button>
    </>
  );
}

/** In the menu with everything else: the app that was used last, and at its right the others. */
export function OpenInItem({ at, close, others }: { at: Conversation; close: () => void; others: () => void }) {
  const it = useStore(at.launch.launcher);
  useEffect(() => void it.look(), [it]);
  const { last } = it;
  return (
    <div className="lscr lopen">
      <button type="button" className="opt" role="menuitem" onClick={() => { if (!last) return others(); close(); it.opens(last, at.launch.folder); }}>
        <span className="lic">{last ? <AppIcon of={last} size={17} /> : <Ui of="folder-open" size={15} color="var(--dim)" />}</span>
        <span className="cut" style={{ flex: 1, textAlign: "left" }}>{last ? `Open in ${last.name}` : "Open in…"}</span>{last && <span className="v">{hint("open-in")}</span>}
      </button>
      {last && <button type="button" className="ib sm" role="menuitem" aria-label="Open in another app" title="Open in another app" onClick={others}><Icon of="CHEV" /></button>}
    </div>
  );
}

export function OpenInMenu({ at, isOn, button, back }: { at: Conversation; isOn: boolean; button: () => Element | null; back?: () => void }) {
  const it = useStore(at.launch);
  const { launcher } = it;
  const { apps, last } = useStore(launcher);
  const close = () => it.shows(null);
  const pick = (does: () => void) => () => { close(); does(); };
  return (
    <Menu isOn={isOn} name="Open in" button={button} close={close}>
      {back ? <button type="button" className="opt lback" aria-label="Back" onClick={back}><span className="lic" style={{ transform: "scaleX(-1)" }}><Icon of="CHEV" /></span>Open in</button>
      : <h3 className="mh">Open in</h3>}
      <div className="lwhere">
        {it.hasTree && (
          <Segments label="Folder">
            <button type="button" className={`sg ${it.isTree ? "on" : ""}`} aria-pressed={it.isTree} onClick={() => it.inTree(true)}>Worktree</button>
            <button type="button" className={`sg ${it.isTree ? "" : "on"}`} aria-pressed={!it.isTree} onClick={() => it.inTree(false)}>Project folder</button>
          </Segments>
        )}
        <code className="cut" title={it.folder}>{it.folder}</code>
      </div>
      <div className="llist">
        {!apps && <ComingRows label="Looking for apps" as="opt" icon={18} rows={[60, 90, 70]} />}
        {apps?.map((app) => (
          <button key={app.path} type="button" className="opt" role="menuitem" title={app.path} onClick={pick(() => launcher.opens(app, it.folder))}>
            <span className="lic"><AppIcon of={app} /></span><span className="cut" style={{ flex: 1, textAlign: "left" }}>{app.name}</span>{app === last && <span className="v">{hint("open-in")}</span>}
          </button>
        ))}
        <button type="button" className="opt" role="menuitem" onClick={pick(() => launcher.shows(it.folder))}><span className="lic"><Ui of="folder-open" size={15} /></span>Finder</button>
      </div>
      <div className="sepl" />
      <button type="button" className="opt" role="menuitem" onClick={pick(() => void launcher.adds(it.folder))}><span className="lic"><Icon of="PLUS" /></span>Add an app…</button>
    </Menu>
  );
}

const saysOf = ({ is, script: { name }, address, code }: Run) =>
  is === "starting" ? `Starting ${name}` : is === "done" ? `${name} finished` : is === "failed" ? `${name} failed with exit code ${code}`
  : address ? `${name} is ready on ${spokenAddress(address)}` : `${name} is running`;

/** Under the terminal of a script: how it goes, and what can be done about it. */
export function RunFoot({ terminal, at }: { terminal: Terminal; at: Conversation }) {
  const it = useStore(at.launch);
  const run = it.runOf(terminal);
  if (!run) return null;
  const { script, is } = run;
  const button = (name: string, does: () => void) => <button type="button" className="ch sml" onClick={does}>{name}</button>;
  return (
    <div className="lfoot">
      <span style={{ color: is === "failed" ? "var(--bad)" : is === "starting" ? "var(--dim)" : "var(--ok)", display: "flex" }}>
        {is === "failed" ? <Icon of="CROSS" /> : is === "done" ? <Icon of="CHECK" /> : <Play size={14} />}
      </span>
      <span className="cut" role="status" style={{ flex: 1 }}>{saysOf(run)}</span>
      {run.isLive && run.address && button("Open page", () => it.page(script.id))}
      {is === "failed" && button("Ask to fix", () => it.asksWhy(script))}
      {run.isLive ? button("Stop", () => it.stop(script.id)) : button("Run again", () => it.start(it.scripts.find((one) => one.id === script.id) ?? script))}
    </div>
  );
}
export const ScriptIcon = ({ isLive }: { isLive: boolean }) => <span style={{ color: isLive ? "var(--ok)" : "var(--dim)", display: "flex" }}><Play size={13} /></span>;

function OneScript({ at, first }: { at: Conversation; first: Script }) {
  const [one, setOne] = useState(first);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [isBusy, setBusy] = useState(false);
  const it = useStore(at.launch);
  const close = () => it.asks(null);
  const isOld = !!first.id;
  const set = (to: Partial<Script>) => { setOne({ ...one, ...to }); setRefusal(null); };
  const tries = async (does: () => Promise<void>) => {
    setBusy(true);
    await does().catch((error: unknown) => setRefusal(Problem.of(error).message));
    setBusy(false);
  };
  const canKeep = !isBusy && !!one.name.trim() && !!one.command.trim();
  const keep = () => canKeep && void tries(() => it.keeps(one, isOld ? first : null));
  const onEnter = (event: React.KeyboardEvent) => { if (event.key === "Enter" && !event.nativeEvent.isComposing) keep(); };
  return (
    <Dialog title={isOld ? first.name : "Add a script"} width={520} close={close}>
      <div className="lbody">
        <div className="card2">
          <label className="srow"><span style={{ flex: 1 }}>Name</span><input data-first="" className="well fld long" type="text" placeholder="Reset my database" value={one.name} spellCheck={false} onKeyDown={onEnter} onChange={(event) => set({ name: event.target.value })} /></label>
          <label className="srow"><span style={{ flex: 1 }}>Command</span><input className="well fld long lcode" type="text" placeholder="dropdb api_dev; createdb api_dev" value={one.command} spellCheck={false} onKeyDown={onEnter} onChange={(event) => set({ command: event.target.value })} /></label>
          <div className="srow">
            <span style={{ flex: 1, minWidth: 0 }}><span className="lb">For</span><span className="hp">{one.isShared ? `Saved in the project’s ${SHARED}` : "Saved on this Mac"}</span></span>
            <Segments label="For">
              <button type="button" className={`sg ${one.isShared ? "" : "on"}`} aria-pressed={!one.isShared} onClick={() => set({ isShared: false })}>Only me</button>
              <button type="button" className={`sg ${one.isShared ? "on" : ""}`} aria-pressed={!!one.isShared} onClick={() => set({ isShared: true })}>Everyone</button>
            </Segments>
          </div>
        </div>
      </div>
      <div className="sbtns">
        {isOld && <button type="button" className="ch lt" style={{ color: "var(--bad)" }} disabled={isBusy} onClick={() => void tries(() => it.drops(first))}>Delete</button>}
        <span className="snote" role="alert">{refusal}</span>
        <button type="button" className="ch lt" onClick={close}>Cancel</button>
        <button type="button" className="ch go" disabled={!canKeep} onClick={keep}>{isOld ? "Save" : "Add"}</button>
      </div>
    </Dialog>
  );
}
