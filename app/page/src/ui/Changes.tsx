import type * as Servo from "servo-protocol";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { changedBy, viewName } from "../model/changes";
import type { Conversation } from "../model/conversation";
import type { Host } from "../model/host";
import { type Diff, excerptOf } from "../model/diff";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { type Node, treeOf } from "../model/tree";
import { filesOf } from "../model/undo";
import { Icon, Ui } from "./icons";
import { Lines } from "./Lines";
import { type Mark, Tree } from "./Tree";

const MARKS: Record<Servo.ChangeStatus, Mark> = {
  added: { letter: "A", title: "Added", color: "var(--ok)" },
  modified: { letter: "M", title: "Changed", color: "var(--need)" },
  deleted: { letter: "D", title: "Removed", color: "var(--bad)" },
  renamed: { letter: "R", title: "Renamed", color: "var(--need)" },
} as never;
const OTHER: Mark = { letter: "M", title: "Changed", color: "var(--need)" };
const IN_IT: Mark = { letter: "•", title: "Changes in it", color: "var(--need)" };

/** From this width on, both sides of a change have room beside each other. */
const TWO = 860;
/** Below this width of the panel, the files stand over their lines. */
const ABOVE = 460;

const Counts = ({ of }: { of: Servo.LineCounts | null | undefined }) => (
  <>
    {!!of?.added && <span style={{ color: "var(--ok)", fontVariantNumeric: "tabular-nums" }}>+{of.added.toLocaleString()}</span>}
    {!!of?.removed && <span style={{ color: "var(--bad)", fontVariantNumeric: "tabular-nums" }}>−{of.removed.toLocaleString()}</span>}
  </>
);

/** What a session changed: its files, and the lines of the chosen one. */
export function Changes({ at, host, isWide, isOpen }: { at: Conversation; host: Host; isWide: boolean; isOpen: boolean }) {
  useStore(at);
  const it = useStore(at.changes);
  const canRead = isOpen && !at.isNew && at.stage.is !== "needs";
  useEffect(() => (canRead ? it.watch() : undefined), [it, canRead]);
  const [hasTree, setTree] = useState(() => localStorage.getItem("tree") !== "off");
  const [menu, setMenu] = useState(false);
  const own = useRef<HTMLDivElement>(null);
  const [isAbove, setAbove] = useState(false);
  useLayoutEffect(() => {
    const see = () => setAbove(own.current!.clientWidth < ABOVE);
    const eye = new ResizeObserver(see);
    eye.observe(own.current!);
    see();
    return () => eye.disconnect();
  }, []);

  const { set, problem } = it;
  const files = set?.files ?? [];
  const byPath = useMemo(() => new Map(files.map((one) => [one.path, one])), [set]);
  const nodes = useMemo(() => treeOf(byPath.keys(), it.shut), [byPath, it.shut]);
  const sum = files.reduce((all, one) => ({ added: all.added + (one.counts?.added ?? 0), removed: all.removed + (one.counts?.removed ?? 0) }), { added: 0, removed: 0 });
  const markOf = (node: Node) =>
    node.kind === "folder" ? (node.isShut ? IN_IT : null) : { ...(MARKS[byPath.get(node.path)!.status] ?? OTHER), counts: byPath.get(node.path)!.counts };

  const agents = at.agents.filter((one) => one.branch);
  const options = [...it.views, ...agents.map((one): Servo.ChangeView => ({ kind: "agent", id: one.id }))];
  const words =
    at.stage.is === "needs" ? "Answer Servo’s question first. The changes stand here after that."
    : problem ? problem.message + (problem.hint ? ` ${problem.hint}` : "")
    : at.isNew || files.length || !it.isRead ? null
    : !set ? "Servo can’t tell what changes here. It needs a Git repository, or its checkpoints plugin."
    : set.notes?.length ? set.notes.join(" ")
    : "No file is different.";
  return (
    <>
      <div ref={own} className="lh" style={{ position: "relative" }}>
        {files.length > 0 && (
          <>
            <button
              type="button" className={`ib sm ${hasTree ? "on" : ""}`} aria-label="File tree" title={hasTree ? "Hide the file tree" : "Show the file tree"} aria-pressed={hasTree}
              onClick={() => {
                localStorage.setItem("tree", hasTree ? "off" : "on");
                setTree(!hasTree);
              }}
            ><Icon of="TREE" /></button>
            <span className="lhs" title={set?.about}><span>{filesOf(files.length)}</span><Counts of={sum} /></span>
          </>
        )}
        <span style={{ flex: 1 }} />
        {!at.isNew && (it.views.some((one) => one.kind === "session" || one.kind === "turn")) && (
          <button type="button" className="ib sm" aria-label="Undo changes to files" title="Undo changes to files" onClick={() => at.openUndo()}><Icon of="UNDO" /></button>
        )}
        {options.length > 0 && (
          <button type="button" className="tx" aria-expanded={menu} title={set?.about} onClick={() => setMenu(!menu)}>
            <span className="cut">{spelled(viewName(it.view, at.agents))}</span><Icon of="DOWN" />
          </button>
        )}
      </div>
      {menu && <button type="button" className="veil" aria-label="Close" onClick={() => setMenu(false)} />}
      <div className={`glass pop tr ${menu ? "on" : ""}`} role="group" aria-label="Which changes" inert={!menu} style={{ position: "absolute", top: 78, right: 10, width: 190, borderRadius: 16, padding: 6, boxSizing: "border-box" }}>
        {options.map((view) => {
          const isOn = JSON.stringify(view) === JSON.stringify(it.view);
          return (
            <button
              key={JSON.stringify(view)} type="button" className="opt" aria-pressed={isOn}
              onClick={() => {
                setMenu(false);
                it.look(view);
              }}
            >
              {view.kind === "agent" && <Icon of="TREEI" />}
              <span className="cut" style={{ flex: 1 }}>{spelled(viewName(view, at.agents))}</span>
              {isOn && <Icon of="TICK" />}
            </button>
          );
        })}
      </div>
      {files.length > 0 && !problem ? (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: isAbove ? "column" : "row", gap: 6, padding: "0 8px 8px" }}>
          {hasTree && <Tree isAbove={isAbove} nodes={nodes} chosen={it.path} choose={(path) => it.choose(path)} fold={(folder) => it.fold(folder)} markOf={markOf} />}
          <File at={at} host={host} isWide={isWide} hasTree={hasTree} />
        </div>
      ) : words ? <p className="none">{words}</p> : at.isNew ? <p className="none">What this session changes stands here.</p> : null}
    </>
  );
}

function File({ at, host, isWide, hasTree }: { at: Conversation; host: Host; isWide: boolean; hasTree: boolean }) {
  const { changes } = at;
  const { file, lines, set } = changes;
  const own = useRef<HTMLDivElement>(null);
  const [hasRoom, setRoom] = useState(false);
  useEffect(() => {
    const eye = new ResizeObserver(([it]) => setRoom(it!.contentRect.width >= TWO));
    eye.observe(own.current!);
    return () => eye.disconnect();
  }, []);
  // What it said last stands until the next lines are there, for the moment that takes.
  const last = useRef<{ path: string; lines: typeof lines } | null>(null);
  if (lines && file) last.current = { path: file.path, lines };
  if (!file) return null;
  const shown = lines ?? (last.current?.path === file.path ? last.current.lines : null);
  const path = set?.root ? `${set.root}/${file.path}` : null;
  // Servo takes lines only from files in the folder that the session works in.
  const inside = path && changes.view.kind !== "agent" && path.startsWith(`${at.cwd}/`) ? path.slice(at.cwd.length + 1) : null;
  const cause = changedBy(file.causes);
  const name = hasTree ? file.path.split("/").at(-1)! : file.path;
  return (
    <div ref={own} className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 28, padding: "0 4px 0 8px", flex: "none" }}>
        <span className="cut" title={file.renamed_from ? `${file.path}, before ${file.renamed_from}` : file.path} style={{ direction: "rtl", textAlign: "left", fontWeight: 500 }}>
          <bdi>{spelled(name)}</bdi>
        </span>
        <Counts of={file.counts} />
        <span style={{ flex: 1 }} />
        {shown?.is === "lines" && shown.diff.canFold && <Whole diff={shown.diff} show={(it) => changes.showWhole(it)} />}
        {inside && file.status !== "deleted" && (
          <button type="button" className="ib sm" aria-label="Attach this file" title="Attach this file" onClick={() => at.attach([{ path: inside }])}><Icon of="CLIP" /></button>
        )}
        {path && file.status !== "deleted" && (
          <button type="button" className="ib sm" aria-label="Open in your editor" title="Open in your editor" onClick={() => host.edit(path)}><Icon of="OUT" /></button>
        )}
      </div>
      {cause && <span className="tx why" title={cause.at_ms === null ? undefined : new Date(cause.at_ms).toLocaleString()}><span className="cut">{cause.text}</span></span>}
      {shown?.is === "lines" ? (
        <Lines
          key={file.path} diff={shown.diff} columns={isWide && hasRoom && shown.diff.hasBoth ? 2 : 1} label={`The lines of ${file.path}`}
          picked={changes.picked} pick={(it) => changes.pick(it)}
        >
          {changes.picked && <Bar key={`${changes.picked.a}`} at={at} path={inside} name={excerptOf(shown.diff, changes.picked, inside ?? file.path)?.name ?? ""} diff={shown.diff} />}
        </Lines>
      ) : (
        <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)", display: "flex" }}>
          {shown && <p className="none" style={{ padding: 20 }}>{shown.is === "words" ? shown.text : shown.problem.message}</p>}
        </div>
      )}
    </div>
  );
}

/** Every line of the file, or only those near its changes. */
function Whole({ diff, show }: { diff: Diff; show: (isWhole: boolean) => void }) {
  const isWhole = !useStore(diff).folds.length;
  const name = isWhole ? "Show only the changes" : "Show the whole file";
  return <button type="button" className={`ib sm ${isWhole ? "on" : ""}`} aria-label={name} title={name} onClick={() => show(!isWhole)}><Ui of={isWhole ? "chevrons-down-up" : "chevrons-up-down"} /></button>;
}

/** What can be done with the picked lines. */
function Bar({ at, path, name, diff }: { at: Conversation; path: string | null; name: string; diff: Parameters<typeof excerptOf>[0] }) {
  const [note, setNote] = useState<string | null>(null);
  const { changes } = at;
  const clear = () => changes.pick(null);
  const attach = (words?: string) => {
    const it = path && changes.picked && excerptOf(diff, changes.picked, path);
    if (!it) return;
    at.attachLines({ excerpt: it.excerpt, ...(words ? { note: words } : {}) });
    clear();
  };
  return (
    <div className="glass selbar in" style={{ top: 5, maxWidth: "calc(100% - 16px)", boxSizing: "border-box" }}>
      <span className="stx">{name}</span>
      {path && note === null && (
        <>
          <button type="button" className="ch go" onClick={() => attach()} style={{ display: "flex", alignItems: "center", gap: 6 }}><Icon of="CLIP" />Attach as context</button>
          <button type="button" className="tx tink" aria-label="Comment" title="Comment" onClick={() => setNote("")}><Icon of="NOTE" /><span className="stl">Comment</span></button>
        </>
      )}
      {note !== null && (
        <>
          <input
            type="text" aria-label="Comment" placeholder="What should change here?" value={note} autoFocus style={{ flex: "0 1 210px", minWidth: 0, paddingLeft: 10, fontSize: 13 }}
            onChange={(event) => setNote(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && note.trim() && !event.nativeEvent.isComposing) attach(note.trim());
              if (event.key === "Escape") setNote(null);
            }}
          />
          <button type="button" className="ch go" disabled={!note.trim()} onClick={() => attach(note.trim())}>Add</button>
        </>
      )}
      <button type="button" className="ib sm" data-clear aria-label="Clear the selection" title="Clear the selection" onClick={clear}><Icon of="X" /></button>
    </div>
  );
}
