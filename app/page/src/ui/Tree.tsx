import type * as Servo from "servo-protocol";
import { type CSSProperties, type ReactNode, createContext, useContext, useLayoutEffect, useRef, useState } from "react";
import type { Look } from "../model/look";
import { Named } from "../model/named";
import { useStore } from "../model/store";
import type { Node } from "../model/tree";
import { spelled } from "../model/seen";
import { Bar, Coming, ComingText, ComingTree } from "./Coming";
import { dragEdge } from "./grip";
import { FileIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";
import { MenuItem, useMenuKeys } from "./RowMenu";
import { isCommand } from "../model/system";

/** Below this width of the panel, the files stand over their lines. */
const ABOVE = 460;

export type Side = NonNullable<Look["tree"]>;
/** Where the owner wants the files. */
export const TreeSide = createContext<Side>("right");
/** The files and their lines, in that order in the document, with the files at `side` of them. */
export const layAt = (side: Side): CSSProperties => ({
  flex: 1, minHeight: 0, display: "flex", flexDirection: side === "above" ? "column" : side === "right" ? "row-reverse" : "row", paddingTop: 4,
  ["--tree" as string]: localStorage.getItem(WIDE) ?? undefined,
});

/** The tree with a file beside it, or under it. */
export const ComingFiles = ({ label, side, hasTree }: { label: string; side: Side; hasTree: boolean }) => (
  <div style={layAt(side)}>
    {hasTree && <div className={`flc ${side === "above" ? "above" : "beside"}`}><ComingTree label={label} /></div>}
    <div className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column", paddingTop: 32 }}>
      <div className="paper" style={{ flex: 1, minHeight: 0 }}><ComingText isCode label="Reading the file" /></div>
    </div>
  </div>
);

/** How wide the owner made the files, in every part of the panel that has them. */
const WIDE = "tree-width";
/** The least that is left to the files, and to their lines. */
const LEAST = { files: 120, lines: 200 };

/** The edge between the files and their lines. A double click gives back the usual width. */
function Edge() {
  const isEnd = useContext(TreeSide) === "left";
  return (
    <div
      className={`grip ${isEnd ? "end" : ""}`}
      onPointerDown={(event) => {
        const files = event.currentTarget.parentElement!;
        const both = files.parentElement!;
        dragEdge(event, files.offsetWidth, (to) => {
          const next = Math.round(Math.max(LEAST.files, Math.min(to, both.clientWidth - LEAST.lines - 22)));
          both.style.setProperty("--tree", `${next}px`);
          return next;
        }, (last) => localStorage.setItem(WIDE, `${last}px`), isEnd);
      }}
      onDoubleClick={(event) => {
        localStorage.removeItem(WIDE);
        event.currentTarget.parentElement!.parentElement!.style.removeProperty("--tree");
      }}
    />
  );
}

/** Where the files stand in what `ref` is on, which can be too narrow for them beside their lines. */
export function useSide(): [ref: React.RefObject<HTMLDivElement | null>, side: Side] {
  const wanted = useContext(TreeSide);
  const own = useRef<HTMLDivElement>(null);
  const [isAbove, setAbove] = useState(false);
  useLayoutEffect(() => {
    const see = () => setAbove(own.current!.clientWidth < ABOVE);
    const eye = new ResizeObserver(see);
    eye.observe(own.current!);
    see();
    return () => eye.disconnect();
  }, []);
  return [own, isAbove ? "above" : wanted];
}

/** Whether the tree is shown, which the app keeps for every part of the panel that has one. */
export function useTree(): [hasTree: boolean, flip: () => void] {
  const [hasTree, setTree] = useState(() => localStorage.getItem("tree") !== "off");
  return [hasTree, () => {
    localStorage.setItem("tree", hasTree ? "off" : "on");
    setTree(!hasTree);
  }];
}

/** What stands at the end of a row. */
export interface Mark {
  /** None is a dot. */
  letter?: string;
  title: string;
  color: string;
  counts?: Servo.LineCounts | null | undefined;
}

/** How wide the menu of a file is. */
const MENU = 206;

function Menu({ x, y, attach, edit, close }: { x: number; y: number; attach: (() => void) | null; edit: (() => void) | null; close: () => void }) {
  const keys = useMenuKeys<HTMLDivElement>(true);
  return (
    <>
      <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} onContextMenu={(event) => { event.preventDefault(); close(); }} />
      <div
        {...keys} className="glass pop tl2 on" role="menu" aria-label="This file"
        style={{ position: "absolute", left: x, top: y, width: MENU, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5, outline: "none" }}
      >
        {attach && <MenuItem name="Attach to the message" icon="paperclip" pick={() => { close(); attach(); }} />}
        {edit && <MenuItem name="Open in your editor" icon="external-link" pick={() => { close(); edit(); }} />}
      </div>
    </>
  );
}

/** What a closed folder has. */
export const IN_IT: Mark = { title: "Changes in it", color: "var(--need)" };

/** Files in their folders. The changes, the files of a project, and a pull request show one. */
export function Tree({ nodes, chosen, isAbove, choose, keep, fold, markOf, isUnsaved, attach, edit, drag, search }: {
  /** Over the lines, where there is no room beside them. */
  isAbove: boolean;
  nodes: Node[]; chosen: string | null; choose: (path: string) => void; keep?: (path: string) => void; fold: (folder: string) => void;
  markOf: (node: Node) => Mark | null;
  /** Whether the owner typed something in it that is not saved. */
  isUnsaved?: (node: Node) => boolean;
  /** What puts the file at `path` into the message, where that can be. */
  attach: (path: string) => (() => void) | null;
  /** What opens it in the owner's editor. */
  edit: (path: string) => (() => void) | null;
  /** What takes it along to another app, where that can be. */
  drag?: (path: string) => (() => void) | null;
  /** The field that finds a file by its name. */
  search?: SearchOf;
}) {
  const [menu, setMenu] = useState<{ path: string; x: number; y: number } | null>(null);
  const opens = (path: string) => (event: React.MouseEvent<HTMLElement>) => {
    event.preventDefault();
    if (!attach(path) && !edit(path)) return;
    const { left, top, width, height } = event.currentTarget.closest("aside")!.getBoundingClientRect();
    setMenu({ path, x: Math.max(8, Math.min(event.clientX - left, width - MENU - 8)), y: Math.min(event.clientY - top, height - 80) });
  };
  return (
    <>
    <div className={`flc ${isAbove ? "above" : "beside"}`}>
    {search && <FoundFiles search={search} choose={choose} keep={keep} attach={attach} opens={opens} markOf={markOf} />}
    <Shown search={search?.of}>
      {nodes.map((it) => {
        if (it.kind === "note") return <div key={it.path} className="row nd note" style={{ "--depth": it.depth } as React.CSSProperties}><span style={{ width: 12, flex: "none" }} /><span className="cut">{it.name}</span></div>;
        if (it.kind === "coming") return (
          <Coming key={it.path} label={it.name}><div className="row nd" style={{ "--depth": it.depth } as React.CSSProperties}><span style={{ width: 12, flex: "none" }} /><Bar w={15} h={15} r={5} /><Bar w={86} /></div></Coming>
        );
        const isFolder = it.kind === "folder";
        const mark = markOf(it);
        const shut = it.kind === "file" ? it.shut : undefined;
        const attaches = isFolder || shut !== undefined ? null : attach(it.path);
        const drags = isFolder || shut !== undefined ? null : drag?.(it.path);
        return (
          <div
            key={`${it.kind} ${it.path}`} className={`ndw ${mark ? "mk" : ""} ${isUnsaved?.(it) ? "uns" : ""}`} {...(drags ? { draggable: true } : {})}
            onDragStart={drags ? (event) => {
              // macOS draws and drops it from here on, not the page.
              event.preventDefault();
              drags();
            } : undefined}
            onContextMenu={isFolder || shut !== undefined ? undefined : opens(it.path)}
          >
          <button
            type="button" className={`row nd ${it.path === chosen && !isFolder ? "on" : ""}`} title={shut === undefined ? it.path : shut || undefined} disabled={shut !== undefined}
            {...(isFolder ? { "aria-expanded": !it.isShut } : { "aria-pressed": it.path === chosen })}
            onClick={() => (isFolder ? fold(it.path) : choose(it.path))} onDoubleClick={() => !isFolder && keep?.(it.path)} style={{ "--depth": it.depth, ...(it.isDim ? { opacity: 0.5 } : {}) } as React.CSSProperties}
          >
            <span style={{ width: 12, flex: "none", color: "var(--dim)" }}>
              {isFolder && <span className={`chev ${it.isShut ? "" : "on"}`}><Icon of="CHEV" /></span>}
            </span>
            {isFolder ? <Ui of={it.isShut ? "folder" : "folder-open"} size={15} color="var(--dim)" /> : <FileIcon path={it.path} size={17} />}
            <span className="cut nn">{spelled(it.name)}</span>
            {!!mark?.counts?.added && <span className="na" style={{ color: "var(--ok)" }}>+{mark.counts.added.toLocaleString()}</span>}
            {!!mark?.counts?.removed && <span className="na" style={{ color: "var(--bad)" }}>−{mark.counts.removed.toLocaleString()}</span>}
            {isUnsaved?.(it) && <span className="unsv" role="img" aria-label="Not saved" title="Not saved" />}
            {mark && <span className="nm2" style={{ color: mark.color }} title={mark.title}>{mark.letter ?? <i className="dot" role="img" aria-label={mark.title} style={{ background: mark.color }} />}</span>}
          </button>
          {attaches && <button type="button" className="ib clp" aria-label={`Attach ${spelled(it.name)} to the message`} title="Attach to the message" onClick={attaches}><Icon of="CLIP" /></button>}
          </div>
        );
      })}
    </Shown>
    {search && <FindFile search={search} choose={choose} keep={keep} />}
    {!isAbove && <Edge />}
    </div>
    {menu && <Menu {...menu} attach={attach(menu.path)} edit={edit(menu.path)} close={() => setMenu(null)} />}
    </>
  );
}

interface SearchOf {
  of: Named;
  withIgnored: boolean;
  /** Has it look among what Git ignores too, where it doesn't. */
  showIgnored?: () => void;
}
const NO_SEARCH = new Named(() => Promise.resolve({ paths: [] }));

/** The rows of the tree, which stay as they are behind what a search found. */
function Shown({ search = NO_SEARCH, children }: { search?: Named | undefined; children: ReactNode }) {
  return <div className="scroll fl" role="group" aria-label="List of files" hidden={useStore(search).isOn}>{children}</div>;
}

/** What the search found, in the place of the tree. */
function FoundFiles({ search, choose, keep, attach, opens, markOf }: {
  search: SearchOf; choose: (path: string) => void; keep: ((path: string) => void) | undefined; attach: (path: string) => (() => void) | null;
  opens: (path: string) => (event: React.MouseEvent<HTMLElement>) => void; markOf: (node: Node) => Mark | null;
}) {
  const it = useStore(search.of);
  const own = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    own.current?.querySelector("[aria-selected=true]")?.scrollIntoView({ block: "nearest" });
  }, [it.path, it.foundFor]);
  if (!it.isOn) return null;
  if (!it.found.length) return (
    <div className="scroll fl">
      <p className="nofi" role="status">No file named “{spelled(it.foundFor!)}”</p>
      {search.showIgnored && <button type="button" className="ch sml ffi" onClick={search.showIgnored}>Show gitignored files</button>}
    </div>
  );
  return (
    <div ref={own} id="found-files" className="scroll fl" role="listbox" aria-label="Files found">
      {it.found.map(({ path, isDim }) => {
        const cut = path.lastIndexOf("/");
        const name = path.slice(cut + 1);
        const [from, length] = [name.toLowerCase().indexOf(it.foundFor!.toLowerCase()), it.foundFor!.length];
        const mark = markOf({ kind: "file", path, name, depth: 0 });
        const attaches = attach(path);
        const isOn = path === it.path;
        return (
          <div key={path} className={`ndw ${mark ? "mk" : ""}`} onContextMenu={opens(path)}>
            <button
              type="button" id={isOn ? "found-file" : undefined} tabIndex={-1} className={`row nd ffr ${isOn ? "on" : ""}`} role="option" aria-selected={isOn} title={path}
              style={isDim ? { opacity: 0.5 } : {}} onClick={() => { it.choose(path); choose(path); }} onDoubleClick={() => keep?.(path)}
            >
              <FileIcon path={path} size={17} />
              <span className="fft">
                <span className="cut">{from < 0 ? spelled(name) : <>{spelled(name.slice(0, from))}<b>{spelled(name.slice(from, from + length))}</b>{spelled(name.slice(from + length))}</>}</span>
                {cut > 0 && <span className="cut ffp">{spelled(path.slice(0, cut))}</span>}
              </span>
              {mark && <span className="nm2" style={{ color: mark.color }} title={mark.title}>{mark.letter}</span>}
            </button>
            {attaches && <button type="button" className="ib clp" aria-label={`Attach ${spelled(name)} to the message`} title="Attach to the message" onClick={attaches}><Icon of="CLIP" /></button>}
          </div>
        );
      })}
    </div>
  );
}

function FindFile({ search, choose, keep }: { search: SearchOf; choose: (path: string) => void; keep: ((path: string) => void) | undefined }) {
  const it = useStore(search.of);
  const own = useRef<HTMLInputElement>(null);
  const clear = () => {
    it.look("", search.withIgnored);
    own.current!.focus({ preventScroll: true });
  };
  return (
    <label className="well ffd">
      <Icon of="FIND" />
      <input
        ref={own} type="text" data-find role="combobox" aria-label="Find a file" placeholder="Find a file" spellCheck={false} autoCapitalize="off" autoCorrect="off" autoComplete="off"
        aria-expanded={it.isOn} aria-controls="found-files" aria-activedescendant={it.isOn && it.path ? "found-file" : undefined}
        value={it.text} onChange={(event) => it.look(event.target.value, search.withIgnored)}
        onKeyDown={(event) => {
          if (event.nativeEvent.isComposing) return;
          if (event.key === "Escape" && it.text) clear();
          else if (event.key === "ArrowDown") it.move(1);
          else if (event.key === "ArrowUp") it.move(-1);
          else if (event.key === "Enter") {
            const { path } = it;
            // What stands there can still be of what was typed before.
            if (path && it.foundFor === it.text.trim()) {
              choose(path);
              if (isCommand(event)) keep?.(path);
            }
          } else return;
          event.preventDefault();
          event.stopPropagation();
        }}
      />
      {it.text && <button type="button" className="ib xs" aria-label="Clear" title="Clear  esc" onClick={clear}><Icon of="X" /></button>}
    </label>
  );
}
