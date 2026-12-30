import type * as Servo from "servo-protocol";
import { useLayoutEffect, useRef, useState } from "react";
import type { Node } from "../model/tree";
import { spelled } from "../model/seen";
import { FileIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";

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

/** Files in their folders. The changes, the files of a project, and a pull request show one. */
/** What a closed folder has. */
export const IN_IT: Mark = { title: "Changes in it", color: "var(--need)" };

export function Tree({ nodes, chosen, isAbove, choose, keep, fold, markOf, isUnsaved }: {
  /** Over the lines, where there is no room beside them. */
  isAbove: boolean;
  nodes: Node[]; chosen: string | null; choose: (path: string) => void; keep?: (path: string) => void; fold: (folder: string) => void;
  markOf: (node: Node) => Mark | null;
  /** Whether the owner typed something in it that is not saved. */
  isUnsaved?: (node: Node) => boolean;
}) {
  return (
    <div className={`scroll fl ${isAbove ? "above" : "beside"}`} role="group" aria-label="List of files">
      {nodes.map((it) => {
        const isFolder = it.kind === "folder";
        const mark = markOf(it);
        const shut = it.kind === "file" ? it.shut : undefined;
        return (
          <button
            key={`${it.kind} ${it.path}`} type="button" className={`row nd ${it.path === chosen && !isFolder ? "on" : ""}`} title={shut === undefined ? it.path : shut || undefined} disabled={shut !== undefined}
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
        );
      })}
    </div>
  );
}
