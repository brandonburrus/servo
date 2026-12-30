import type * as Servo from "servo-protocol";
import { useLayoutEffect, useRef, useState } from "react";
import type { Node } from "../model/tree";
import { spelled } from "../model/seen";
import { FileIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";
import { MenuItem, useMenuKeys } from "./RowMenu";

/** Below this width of the panel, the files stand over their lines. */
const ABOVE = 460;

/** Whether what `ref` is on is too narrow for the files beside their lines. */
export function useAbove(): [ref: React.RefObject<HTMLDivElement | null>, isAbove: boolean] {
  const own = useRef<HTMLDivElement>(null);
  const [isAbove, setAbove] = useState(false);
  useLayoutEffect(() => {
    const see = () => setAbove(own.current!.clientWidth < ABOVE);
    const eye = new ResizeObserver(see);
    eye.observe(own.current!);
    see();
    return () => eye.disconnect();
  }, []);
  return [own, isAbove];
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
export function Tree({ nodes, chosen, isAbove, choose, keep, fold, markOf, isUnsaved, attach, edit }: {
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
    <div className={`scroll fl ${isAbove ? "above" : "beside"}`} role="group" aria-label="List of files">
      {nodes.map((it) => {
        const isFolder = it.kind === "folder";
        const mark = markOf(it);
        const shut = it.kind === "file" ? it.shut : undefined;
        const attaches = isFolder || shut !== undefined ? null : attach(it.path);
        return (
          <div key={`${it.kind} ${it.path}`} className={`ndw ${mark ? "mk" : ""} ${isUnsaved?.(it) ? "uns" : ""}`} onContextMenu={isFolder || shut !== undefined ? undefined : opens(it.path)}>
          <button
            type="button" className={`row nd ${it.path === chosen && !isFolder ? "on" : ""}`} title={shut === undefined ? it.path : shut || undefined} disabled={shut !== undefined}
            {...(isFolder ? { "aria-expanded": !it.isShut } : { "aria-pressed": it.path === chosen })}
            onClick={() => (isFolder ? fold(it.path) : choose(it.path))} onDoubleClick={() => !isFolder && keep?.(it.path)} style={{ "--depth": it.depth, ...(it.isDim ? { opacity: 0.55 } : {}) } as React.CSSProperties}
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
    </div>
    {menu && <Menu {...menu} attach={attach(menu.path)} edit={edit(menu.path)} close={() => setMenu(null)} />}
    </>
  );
}
