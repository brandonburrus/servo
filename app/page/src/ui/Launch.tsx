import { type ReactNode, useEffect, useRef, useState } from "react";
import { APPS, type Script, fresh, launch } from "../model/launch";
import { APP_ICONS } from "../model/launch-icons";
import type { Conversation } from "../model/conversation";
import { useStore } from "../model/store";
import type { Terminal } from "../model/terminals";
import { useBelow } from "./below";
import { Dialog } from "./Dialog";
import { FileIcon } from "./FileIcon";
import { Icon, Line, Logo, Ui } from "./icons";
import { useMenuKeys } from "./RowMenu";
import { Segments } from "./Segments";
import "../design/launch.css";

const PLAY = "M5 3.2v9.6a.6.6 0 0 0 .92.5l7.4-4.8a.6.6 0 0 0 0-1L5.92 2.7A.6.6 0 0 0 5 3.2Z";
const SQUARE = "M5.2 4.2h5.600a1 1 0 0 1 1 1v5.600a1 1 0 0 1-1 1H5.200a1 1 0 0 1-1-1V5.200a1 1 0 0 1 1-1Z";
const Play = ({ size = 15 }: { size?: number }) => <Line d={PLAY} size={size} />;
const Square = ({ size = 15 }: { size?: number }) => <Line d={SQUARE} size={size} />;
const AppIcon = ({ of, size = 18 }: { of: string; size?: number }) => <img src={APP_ICONS[of]} alt="" width={size} height={size} style={{ flex: "none" }} />;
const nameOf = (id: string) => APPS.find(([it]) => it === id)![1];

/** The files that the icons of files have no own one for, or that are better known by who reads them. */
const SOURCES: [RegExp, ReactNode][] = [
  [/^\.github\//, <Logo provider="GitHub" size={14} />], [/^\.codex\//, <Logo provider="OpenAI" size={14} />],
  [/^\.zed\//, <AppIcon of="zed" size={15} />], [/^\.vscode\//, <FileIcon path="vscode.code-workspace" size={15} />],
  [/^\.cargo\/|Makefile\.toml$/, <FileIcon path="a.rs" size={15} />], [/composer\.json$/, <FileIcon path="a.php" size={15} />], [/Procfile/, <FileIcon path="Procfile" size={15} />],
];
const Head = ({ from }: { from: string | null | "pinned" }) => (
  <h3 className="mh">
    <span className="lic">{from === "pinned" ? <Ui of="pin" size={14} /> : !from ? <Ui of="square-terminal" size={14} /> : SOURCES.find(([it]) => it.test(from))?.[1] ?? <FileIcon path={from} size={15} />}</span>
    <span className="cut">{from === "pinned" ? "Pinned" : from ?? "Added here"}</span>
  </h3>
);

/** MOCK. The scripts of the project, over the conversation. */
export function LaunchButtons({ at }: { at: Conversation }) {
  const it = useStore(launch);
  useEffect(() => { launch.at = at; }, [at]);
  const run = useRef<HTMLButtonElement>(null);
  const script = it.chosen;
  const state = script && it.runs.get(script.id);
  const isLive = state?.is === "running" || state?.is === "starting";
  const flip = () => it.put({ open: it.open === "run" ? null : "run" });
  useEffect(() => {
    const keys = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.altKey) return;
      if (event.code === "KeyR" && !event.shiftKey) { event.preventDefault(); if (!script) flip(); else if (isLive) it.stop(script.id); else it.start(script); }
      if (event.code === "KeyO" && event.shiftKey) { event.preventDefault(); if (it.app) it.opens(nameOf(it.app)); else it.put({ open: "apps" }); }
    };
    addEventListener("keydown", keys);
    return () => removeEventListener("keydown", keys);
  });
  return (
    <>
      <span className="glass cap grp lnch">
        <button
          type="button" className={`ib ${isLive ? "live" : ""}`} onClick={() => (!script ? flip() : isLive ? it.stop(script.id) : it.start(script))}
          aria-label={!script ? "Run a script" : isLive ? `Stop ${script.name}` : `Run ${script.name}`} title={!script ? "Run a script  ⌘R" : `${isLive ? "Stop" : "Run"} ${script.name}  ⌘R`}
        >{isLive ? <Square /> : <Play />}</button>
        <button ref={run} type="button" className="ib dn" aria-label="Scripts" title="Scripts" aria-haspopup="menu" aria-expanded={it.open === "run"} onClick={flip}><Icon of="DOWN" /></button>
      </span>
      {it.open === "run" && <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed" }} onClick={() => it.put({ open: null })} />}
      <Menu isOn={it.open === "run"} name="Scripts" button={() => run.current} close={() => it.put({ open: null })}><Scripts /></Menu>
      {it.said && <div className="glass lsaid in" role="status">{it.said}</div>}
      {it.dialog && <OneScript key={it.dialog.id} first={it.dialog} />}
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

function Scripts() {
  const it = useStore(launch);
  const [sought, setSought] = useState("");
  useEffect(() => { if (it.open !== "run") setSought(""); }, [it.open]);
  const has = (one: Script) => `${one.name} ${one.does} ${one.from ?? ""}`.toLowerCase().includes(sought.trim().toLowerCase());
  const row = (one: Script, isPin = false) => {
    const run = it.runs.get(one.id);
    const isLive = run?.is === "running" || run?.is === "starting";
    const says = run?.is === "running" ? (run.address ?? "Running") : run?.is === "starting" ? "Starting" : run?.is === "failed" ? "Failed" : null;
    return (
      <div key={one.id} className={`lscr ${isLive ? "lrun" : ""}`}>
        <button type="button" className="opt" role="menuitem" title={one.command} onClick={() => (isLive || run?.is === "failed" ? it.log(one.id) : it.start(one))}>
          <span className="lic">{isLive ? <span role="img" aria-label="Running" style={{ color: "var(--ok)", display: "flex" }}><Play /></span> : run?.is === "failed" ? <span style={{ color: "var(--bad)", display: "flex" }}><Icon of="CROSS" /></span> : <Play />}</span>
          <span className="cut lnm">{one.name}</span>
          {says ? <span className="v lsr cut">{says}</span> : isPin && one.from ? <span className="v lsr cut">{one.from}</span> : <code className="v lsr cut">{one.does}</code>}
        </button>
        <span className="lact">
          {isLive && <button type="button" className="ib sm lstop" aria-label={`Stop ${one.name}`} title="Stop" onClick={() => it.stop(one.id)}><Square size={14} /></button>}
          {run?.address && <button type="button" className="ib sm" aria-label={`Open the page of ${one.name}`} title="Open the page" onClick={() => it.page(one.id)}><Ui of="globe" size={14} /></button>}
          {!one.from && !isLive && <button type="button" className="ib sm" aria-label={`Edit ${one.name}`} title="Edit" onClick={() => it.put({ open: null, dialog: one })}><Ui of="pencil" size={14} /></button>}
          <button type="button" className="ib sm" aria-label={`${isPin ? "Unpin" : "Pin"} ${one.name}`} title={isPin ? "Unpin" : "Pin to the top"} onClick={() => it.pin(one.id)}><Ui of={isPin ? "pin-off" : "pin"} size={14} /></button>
        </span>
      </div>
    );
  };
  const pinned = it.pins.flatMap((id) => it.scripts.filter((one) => one.id === id)).filter(has);
  const rest = it.scripts.filter((one) => !it.pins.includes(one.id) && has(one));
  const files = [...new Set(rest.map((one) => one.from))].sort((a, b) => Number(!b) - Number(!a));
  return (
    <>
      {it.scripts.length > 8 && <label className="lfind"><Icon of="FIND" /><input type="text" placeholder="Find a script" aria-label="Find a script" value={sought} spellCheck={false} onChange={(event) => setSought(event.target.value)} /></label>}
      <div className="llist">
        {pinned.length > 0 && <div><Head from="pinned" />{pinned.map((one) => row(one, true))}</div>}
        {files.map((from) => <div key={from ?? ""}><Head from={from} />{rest.filter((one) => one.from === from).map((one) => row(one))}</div>)}
        {!it.scripts.length ? <p className="lsay">This project has no scripts that Servo knows, such as those in a package.json, a Makefile or a Taskfile.</p> : !pinned.length && !rest.length && <p className="lsay">No script has “{sought}”.</p>}
      </div>
      <div className="sepl" />
      <button type="button" className="opt" role="menuitem" onClick={() => it.put({ open: null, dialog: fresh() })}><span className="lic"><Icon of="PLUS" /></span>Add a script…</button>
    </>
  );
}

/** In the menu with everything else: the app that was used last, and at its right the others. */
export function OpenInItem({ close, others }: { close: () => void; others: () => void }) {
  const it = useStore(launch);
  const { app } = it;
  return (
    <div className="lscr lopen">
      <button type="button" className="opt" role="menuitem" onClick={() => { if (!app) return others(); close(); it.opens(nameOf(app)); }}>
        <span className="lic">{app ? <AppIcon of={app} size={17} /> : <Ui of="folder-open" size={15} color="var(--dim)" />}</span><span style={{ flex: 1, textAlign: "left" }}>{app ? `Open in ${nameOf(app)}` : "Open in…"}</span>{app && <span className="v">⇧⌘O</span>}
      </button>
      {app && <button type="button" className="ib sm" role="menuitem" aria-label="Open in another app" title="Open in another app" onClick={others}><Icon of="CHEV" /></button>}
    </div>
  );
}

export function OpenInMenu({ isOn, button, close, back }: { isOn: boolean; button: () => Element | null; close: () => void; back: () => void }) {
  const it = useStore(launch);
  const pick = (does: () => void) => () => { close(); does(); };
  return (
    <Menu isOn={isOn} name="Open in" button={button} close={close}>
      <button type="button" className="opt lback" aria-label="Back" onClick={back}><span className="lic" style={{ transform: "scaleX(-1)" }}><Icon of="CHEV" /></span>Open in</button>
      <div className="lwhere">
        <Segments label="Folder">
          <button type="button" className={`sg ${it.isTree ? "on" : ""}`} aria-pressed={it.isTree} onClick={() => it.put({ isTree: true })}>Worktree</button>
          <button type="button" className={`sg ${it.isTree ? "" : "on"}`} aria-pressed={!it.isTree} onClick={() => it.put({ isTree: false })}>Project folder</button>
        </Segments>
        <code className="cut" title={it.folder}>{it.folder}</code>
      </div>
      {APPS.map(([id, name]) => (
        <button key={id} type="button" className="opt" role="menuitem" onClick={pick(() => it.opens(name, id))}>
          <span className="lic"><AppIcon of={id} /></span><span className="cut" style={{ flex: 1, textAlign: "left" }}>{name}</span>{id === it.app && <span className="v">⇧⌘O</span>}
        </button>
      ))}
      <button type="button" className="opt" role="menuitem" onClick={pick(() => it.opens("Finder"))}><span className="lic"><Ui of="folder-open" size={15} /></span>Finder</button>
      <div className="sepl" />
      <button type="button" className="opt" role="menuitem" onClick={pick(() => it.says("Chooses an app from Applications"))}><span className="lic"><Icon of="PLUS" /></span>Add an app…</button>
    </Menu>
  );
}

/** Under the terminal of a script: how it goes, and what can be done about it. */
export function RunFoot({ terminal, at }: { terminal: Terminal; at: Conversation }) {
  const it = useStore(launch);
  const [id, run] = it.runOf(terminal) ?? [];
  const script = it.scripts.find((one) => one.id === id);
  if (!run || !script) return null;
  return (
    <div className="lfoot" role="status">
      {run.is === "failed" ? <span style={{ color: "var(--bad)", display: "flex" }}><Icon of="CROSS" /></span> : run.is === "done" ? <span style={{ color: "var(--ok)", display: "flex" }}><Icon of="CHECK" /></span> : <span style={{ color: run.is === "running" ? "var(--ok)" : "var(--dim)", display: "flex" }}><Play size={14} /></span>}
      <span className="cut" style={{ flex: 1 }}>
        {run.is === "starting" ? `Starting ${script.name}` : run.is === "done" ? `${script.name} finished` : run.is === "failed" ? `${script.name} failed with exit code ${run.code}` : `${script.name} is ready on ${run.address}`}
      </span>
      {run.is === "running" && <button type="button" className="ch sml" onClick={() => it.page(id!)}>Open page</button>}
      {run.is === "failed" && <button type="button" className="ch sml" onClick={() => { at.puts("Find out why the load test fails, and fix it"); at.attachText("test result: FAILED. p99 was 812 ms, and 250 ms is allowed\ntask: Failed to run task \"test:load\": exit status 1"); at.toField?.(); }}>Ask to fix</button>}
      {run.is === "failed" || run.is === "done" ? <button type="button" className="ch sml" onClick={() => it.start(script)}>Run again</button>
      : <button type="button" className="ch sml" onClick={() => it.stop(id!)}>Stop</button>}
    </div>
  );
}
export const ScriptIcon = () => <Play size={13} />;

function OneScript({ first }: { first: Script }) {
  const [one, setOne] = useState(first);
  const it = useStore(launch);
  const close = () => it.put({ dialog: null });
  const isOld = it.scripts.some((other) => other.id === one.id);
  const set = (to: Partial<Script>) => setOne({ ...one, ...to });
  return (
    <Dialog title={isOld ? first.name : "Add a script"} width={520} close={close}>
      <div className="lbody">
        <div className="card2">
          <label className="srow"><span style={{ flex: 1 }}>Name</span><input data-first="" className="well fld long" type="text" placeholder="Reset my database" value={one.name} spellCheck={false} onChange={(event) => set({ name: event.target.value })} /></label>
          <label className="srow"><span style={{ flex: 1 }}>Command</span><input className="well fld long lcode" type="text" placeholder="dropdb api_dev; createdb api_dev" value={one.command} spellCheck={false} onChange={(event) => set({ command: event.target.value, does: event.target.value })} /></label>
          <div className="srow">
            <span style={{ flex: 1, minWidth: 0 }}><span className="lb">For</span><span className="hp">{one.isShared ? "Saved in the project’s .servo.json" : "Saved on this Mac"}</span></span>
            <Segments label="For">
              <button type="button" className={`sg ${one.isShared ? "" : "on"}`} aria-pressed={!one.isShared} onClick={() => set({ isShared: false })}>Only me</button>
              <button type="button" className={`sg ${one.isShared ? "on" : ""}`} aria-pressed={!!one.isShared} onClick={() => set({ isShared: true })}>Everyone</button>
            </Segments>
          </div>
        </div>
      </div>
      <div className="sbtns">
        {isOld ? <button type="button" className="ch lt" style={{ color: "var(--bad)" }} onClick={() => it.drops(one.id)}>Delete</button> : null}
        <span className="snote" />
        <button type="button" className="ch lt" onClick={close}>Cancel</button>
        <button type="button" className="ch go" disabled={!one.name.trim() || !one.command.trim()} onClick={() => it.keeps(one)}>{isOld ? "Save" : "Add"}</button>
      </div>
    </Dialog>
  );
}
