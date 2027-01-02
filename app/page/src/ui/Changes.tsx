import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { changedBy, viewName } from "../model/changes";
import type { Conversation } from "../model/conversation";
import { kindByName, kindOfText } from "../model/kinds";
import type { Host } from "../model/host";
import type { Place } from "../model/place";
import { type Diff, excerptOf } from "../model/diff";
import { type Thread, isOpen, lineOf, threadsOf } from "../model/pulls";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import { type Node, treeOf } from "../model/tree";
import { filesOf } from "../model/undo";
import { sentence, told } from "../model/words";
import { useBelow } from "./below";
import { ComingText } from "./Coming";
import { Icon, Ui } from "./icons";
import { FindInText } from "./FindInFile";
import { Lines } from "./Lines";
import { PickedBar } from "./PickedBar";
import { AskToFix, Notes, askAbout } from "./PullParts";
import { Segments } from "./Segments";
import { Compared, FORMS, type Side, hasSides } from "./ComparedView";
import { ComingFiles, IN_IT, type Mark, Tree, layAt, useSide, useTree } from "./Tree";

export const MARKS: Record<Servo.ChangeStatus, Mark> = {
  added: { letter: "A", title: "Added", color: "var(--ok)" },
  modified: { letter: "M", title: "Changed", color: "var(--need)" },
  deleted: { letter: "D", title: "Removed", color: "var(--bad)" },
  renamed: { letter: "R", title: "Renamed", color: "var(--need)" },
} as never;
export const OTHER: Mark = { letter: "M", title: "Changed", color: "var(--need)" };

/** From this width on, both sides of a change have room beside each other. */
export const TWO = 860;

export const Counts = ({ of }: { of: Servo.LineCounts | null | undefined }) => (
  <>
    {!!of?.added && <span style={{ color: "var(--ok)", fontVariantNumeric: "tabular-nums" }}>+{of.added.toLocaleString()}</span>}
    {!!of?.removed && <span style={{ color: "var(--bad)", fontVariantNumeric: "tabular-nums" }}>−{of.removed.toLocaleString()}</span>}
  </>
);

/** What a session changed: its files, and the lines of the chosen one. */
export function Changes({ at, place, host, isWide, isOpen }: { at: Conversation; place: Place; host: Host; isWide: boolean; isOpen: boolean }) {
  useStore(at);
  const it = useStore(at.changes);
  const canRead = isOpen && at.hasFolder && at.stage.is !== "needs";
  useEffect(() => (canRead ? it.watch() : undefined), [it, canRead]);
  const [hasTree, flipTree] = useTree();
  const [menu, setMenu] = useState(false);
  const all = useStore(at.repository);
  // Its lines are those of the files here only while the folder is on its branch.
  const mine = at.pull?.number === at.pullHere?.number ? at.pull : null;
  const number = mine && (mine.state === "open" || mine.state === "draft") ? mine.number : null;
  // What reviewers wrote on the session's pull request stands under the lines here too.
  useEffect(() => (canRead && number !== null ? all.watch(number) : undefined), [all, number, canRead]);
  const pull = number === null ? null : all.page(number).pull;

  const [own, side] = useSide();
  const isAbove = side === "above";
  const which = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  useBelow(menu, () => which.current, list, side === "right" ? "left" : "right");

  const { set, problem } = it;
  const files = (at.hasFolder && set?.files) || [];
  const byPath = useMemo(() => new Map(files.map((one) => [one.path, one])), [set, at.hasFolder]);
  const nodes = useMemo(() => treeOf(byPath.keys(), it.shut), [byPath, it.shut]);
  const sum = files.reduce((all, one) => ({ added: all.added + (one.counts?.added ?? 0), removed: all.removed + (one.counts?.removed ?? 0) }), { added: 0, removed: 0 });
  const markOf = (node: Node) =>
    node.kind === "folder" ? (node.isShut ? IN_IT : null) : { ...(MARKS[byPath.get(node.path)!.status] ?? OTHER), counts: byPath.get(node.path)!.counts };

  /** Where a file is on the disk, when it is there. */
  const placeOf = (path: string) => (set?.root && byPath.get(path)?.status !== "deleted" ? `${set.root}/${path}` : null);

  const agents = at.agents.filter((one) => one.branch);
  const options = [...it.views, ...agents.map((one): Servo.ChangeView => ({ kind: "agent", id: one.id }))];
  const words =
    at.stage.is === "needs" ? "Answer Servo’s question first. The changes stand here after that."
    : problem && at.hasFolder ? told(problem)
    : files.length || (at.hasFolder && !it.isRead) ? null
    : at.isNew ? "What this session changes stands here."
    : !set ? "Servo can’t tell what changes here. It needs a Git repository, or its checkpoints plugin."
    : set.notes?.length ? set.notes.map(sentence).join(" ")
    : "No file is different.";
  return (
    <>
      <div ref={own} className={`lh ${side === "right" ? "trR" : ""}`} style={{ position: "relative" }}>
        {files.length > 0 && (
          <>
            <button
              type="button" className={`ib sm ${hasTree ? "on" : ""}`} aria-label="File tree" title={hasTree ? "Hide the file tree" : "Show the file tree"} aria-pressed={hasTree}
              onClick={flipTree}
            ><Icon of="TREE" /></button>
            <span className="lhs" title={set?.about}><span>{filesOf(files.length)}</span><Counts of={sum} /></span>
          </>
        )}
        <span style={{ flex: 1 }} />
        {!at.isNew && (it.views.some((one) => one.kind === "session" || one.kind === "turn")) && (
          <button type="button" className="ib sm" aria-label="Undo changes to files" title="Undo changes to files" onClick={() => at.openUndo()}><Icon of="UNDO" /></button>
        )}
        {options.length > 0 && (!at.isNew || files.length > 0) && (
          <button ref={which} type="button" className="tx" aria-expanded={menu} title={set?.about} onClick={() => setMenu(!menu)}>
            <span className="cut">{spelled(viewName(it.view, at.agents))}</span><Icon of="DOWN" />
          </button>
        )}
      </div>
      {menu && <button type="button" className="veil" aria-label="Close" onClick={() => setMenu(false)} />}
      <div ref={list} className={`glass pop ${side === "right" ? "tl2" : "tr"} ${menu ? "on" : ""}`} role="group" aria-label="Which changes" inert={!menu} style={{ position: "absolute", top: 0, left: 0, width: 190, borderRadius: 16, padding: 6, boxSizing: "border-box" }}>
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
        <div style={layAt(side)}>
          {hasTree && <Tree
            isAbove={isAbove} nodes={nodes} chosen={it.path}
            attach={(path) => {
              const whole = it.view.kind === "agent" ? null : placeOf(path);
              const inside = whole && at.pathIn(whole);
              return inside ? () => at.attach([{ path: inside }]) : null;
            }}
            edit={(path) => {
              const whole = placeOf(path);
              return whole && !host.isAway ? () => host.edit(whole) : null;
            }}
            drag={(path) => {
              const whole = placeOf(path);
              return whole && host.drag ? () => host.drag!(whole) : null;
            }}
            choose={(path) => it.choose(path)} fold={(folder) => it.fold(folder)} markOf={markOf}
          />}
          {it.missing
            ? <p className="none">{`${spelled(it.missing)} is not different any more. Something later undid the change or gave the file another name.`}</p>
            : <File at={at} host={host} place={place} isWide={isWide} hasTree={hasTree} pull={pull} />}
        </div>
      ) : words ? <p className="none">{words}</p>
      : <ComingFiles label="Reading what changed" side={side} hasTree={hasTree} />}
    </>
  );
}

const NO_NOTES: ReadonlyMap<number, ReactNode> = new Map();

function File({ at, host, place, isWide, hasTree, pull }: { pull: Servo.Pull | null; at: Conversation; host: Host; place: Place; isWide: boolean; hasTree: boolean }) {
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
  const diff = lines?.is === "lines" ? lines.diff : null;
  const notes = useMemo(() => {
    if (!diff || !pull || !file || changes.view.kind === "agent") return NO_NOTES;
    const places = new Map<number, Thread[]>();
    for (const one of threadsOf(pull)) {
      const line = one.place.path === file.path && isOpen(one) ? lineOf(diff, one) : null;
      if (line !== null) places.set(line, [...(places.get(line) ?? []), one]);
    }
    const { number, url } = pull.summary;
    return new Map([...places].map(([line, some]) => [line, <Notes threads={some} me={at.me} url={url} fix={(it) => <AskToFix at={at} ask={askAbout(number, [it])} isPlain />} />]));
  }, [diff, pull, file?.path]);
  const [isSource, setSource] = useState(false);
  const [side, setSide] = useState<Side>("after");
  const [open, setOpen] = useState<string | null>(null);
  if (!file) return null;
  const shown = lines ?? (last.current?.path === file.path ? last.current.lines : null);
  const seenAs = shown?.is === "words" && shown.isBinary ? kindByName(file.path) : shown?.is === "lines" ? kindOfText(file.path) : null;
  const isText = shown?.is === "lines";
  const hasView = seenAs !== null && !(isText && isSource);
  const hides = isText && !!shown.hidden && open !== file.path;
  const lined = !isText ? null : hides ? shown.hidden! : shown.diff;
  const path = set?.root ? `${set.root}/${file.path}` : null;
  const inside = path && changes.view.kind !== "agent" ? at.pathIn(path) : null;
  const cause = changedBy(file.causes);
  // The steps of an agent are its own, and what it changed says nothing of them.
  const call = changes.view.kind === "agent" ? null : cause?.call;
  const when = cause?.at_ms == null ? undefined : new Date(cause.at_ms).toLocaleString();
  const name = hasTree ? file.path.split("/").at(-1)! : file.path;
  return (
    <div ref={own} className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column" }}>
      <div className="fhead">
        <span className="cut" title={file.renamed_from ? `${file.path}, before ${file.renamed_from}` : file.path}>
          <bdi>{spelled(name)}</bdi>
        </span>
        <Counts of={file.counts} />
        <span style={{ flex: 1 }} />
        {isText && shown.hidden && (
          <button type="button" className="ib sm" aria-label={hides ? "Show the values" : "Hide the values"} title={hides ? "Show the values" : "Hide the values"} aria-pressed={!hides} onClick={() => { changes.pick(null); setOpen(hides ? file.path : null); }}><Ui of={hides ? "eye" : "eye-off"} size={16} /></button>
        )}
        {hasView && hasSides(file, seenAs) && (
          <Segments label="Which one" className="pvw">
            {([["Before", "before"], ["After", "after"]] as const).map(([name, to]) => <button key={to} type="button" className={`sg ${side === to ? "on" : ""}`} aria-pressed={side === to} onClick={() => setSide(to)}>{name}</button>)}
          </Segments>
        )}
        {isText && seenAs && (
          <Segments label="Show the change as" className="pvw">
            {FORMS.map(([name, icon, to]) => <button key={name} type="button" className={`sg ${isSource === to ? "on" : ""}`} aria-label={name} title={name} aria-pressed={isSource === to} onClick={() => setSource(to)}><Ui of={icon} size={14} stroke={1.4} /></button>)}
          </Segments>
        )}
        {!hasView && lined?.canFold && <Whole diff={lined} show={(it) => changes.showWhole(it)} />}
      </div>
      {cause && (call
        ? <button type="button" className="tx why" title={`${when}\nShow this step in the inspector`} onClick={() => place.inspect(false, call)}><span className="cut">{cause.text}</span></button>
        : <span className="tx why" title={when}><span className="cut">{cause.text}</span></span>)}
      {lined && !hasView && <FindInText find={at.inFile} />}
      {hasView ? (
        <Compared key={file.path} at={inside ? at : null} changes={changes} file={file} path={inside ?? file.path} is={seenAs} side={side} show={path && file.status !== "deleted" && !host.isAway ? () => host.reveal(path) : null} toLines={isText ? () => setSource(true) : null} />
      ) : lined ? (
        <Lines
          find={at.inFile}
          key={`${file.path} ${hides}`} diff={lined} columns={isWide && hasRoom && lined.hasBoth ? 2 : 1} label={`The lines of ${file.path}`}
          notes={notes} picked={changes.picked} pick={(it) => changes.pick(it)}
        >
          {changes.picked && <PickedBar key={`${changes.picked.a}`} at={at} canAttach={!!inside} of={excerptOf(lined, changes.picked, inside ?? file.path)} clear={() => changes.pick(null)} />}
        </Lines>
      ) : (
        <div className="paper" style={{ flex: 1, minHeight: 0, display: "flex" }}>
          {shown ? <p className="none" style={{ padding: 20 }}>{shown.is === "words" ? shown.text : shown.is === "failed" ? shown.problem.message : ""}</p> : <ComingText isCode label="Reading the lines" />}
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
