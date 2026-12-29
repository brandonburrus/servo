import type { Node } from "../model/tree";
import { FileIcon } from "./FileIcon";
import { Icon, Ui } from "./icons";

/** What stands at the end of a row. */
export interface Mark {
  letter: string;
  title: string;
  color: string;
}

/** Files in their folders. The changes, the files of a project, and a pull request show one. */
export function Tree({ nodes, chosen, choose, fold, markOf }: {
  nodes: Node[]; chosen: string | null; choose: (path: string) => void; fold: (folder: string) => void;
  markOf: (node: Node) => Mark | null;
}) {
  return (
    <div className="scroll fl beside" role="group" aria-label="List of files">
      {nodes.map((it) => {
        const isFolder = it.kind === "folder";
        const mark = markOf(it);
        return (
          <button
            key={`${it.kind} ${it.path}`} type="button" className={`row nd ${it.path === chosen && !isFolder ? "on" : ""}`} title={it.path}
            {...(isFolder ? { "aria-expanded": !it.isShut } : { "aria-pressed": it.path === chosen })}
            onClick={() => (isFolder ? fold(it.path) : choose(it.path))} style={{ paddingLeft: 4 + it.depth * 14 }}
          >
            <span style={{ width: 12, flex: "none", color: "var(--dim)" }}>
              {isFolder && <span className={`chev ${it.isShut ? "" : "on"}`}><Icon of="CHEV" /></span>}
            </span>
            {isFolder ? <Ui of={it.isShut ? "folder" : "folder-open"} size={15} color="var(--dim)" /> : <FileIcon path={it.path} size={17} />}
            <span className="cut nn">{it.name}</span>
            {mark && <span className="nm2" style={{ color: mark.color }} title={mark.title}>{mark.letter}</span>}
          </button>
        );
      })}
    </div>
  );
}
