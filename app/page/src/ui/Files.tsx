import type * as Servo from "servo-protocol";
import { type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { Diff, excerptOf } from "../model/diff";
import { NONE, type Edit } from "../model/edits";
import { type Spot, apart, isElsewhere, isHeld, isMarkdown } from "../model/files";
import type { Host } from "../model/host";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import type { Node } from "../model/tree";
import { Icon, Ui } from "./icons";
import { FileIcon } from "./FileIcon";
import { type TabOf, Tabs } from "./Tabs";
import { useSpot } from "./spot";
import { Editor } from "./Editor";
import { Lines } from "./Lines";
import { PickedBar } from "./PickedBar";
import { useLight } from "./App";
import { Doc, Pictures } from "./Rich";
import { IN_IT, type Mark, Tree, useAbove, useTree } from "./Tree";
import { Segments } from "./Segments";

const CHANGED: Mark = { letter: "M", title: "Changed", color: "var(--need)" };
const ADDED: Mark = { letter: "A", title: "Added", color: "var(--ok)" };
/** The folders of a file, up to the last slash, and its name. */
const split = (path: string): [folder: string, name: string] => [isHeld(path) ? "" : path.slice(0, path.lastIndexOf("/") + 1), path.slice(path.lastIndexOf("/") + 1)];
const NO_LINES: ReadonlySet<number> = new Set();

/** The files of the folder that a session works in, which can be read and edited here. */
export function Files({ at, host, isOpen, opensFormatted }: { at: Conversation; host: Host; isOpen: boolean; opensFormatted: boolean }) {
  useStore(at);
  const it = useStore(at.files);
  const edits = useStore(it.edits);
  const changes = useStore(at.changes);
  const canReadChanges = isOpen && !at.isNew && at.stage.is === "open";
  useEffect(() => (isOpen ? it.watch() : undefined), [it, isOpen, at.cwd]);
  // What changed is marked here too, once the session runs. Looking at files starts none.
  useEffect(() => (canReadChanges ? changes.watch() : undefined), [changes, canReadChanges]);
  const { saves } = edits;
  useEffect(() => {
    // Reading them takes a while in a large repository.
    const timer = saves ? setTimeout(() => changes.touch(), 1500) : undefined;
    return () => clearTimeout(timer);
  }, [changes, saves]);
  const [own, isAbove] = useAbove();
  const [hasTree, flipTree] = useTree();

  // A folder that a message names is seen in the tree, and a file has its row in view.
  useEffect(() => {
    const { toRow } = it;
    if (!toRow || !isOpen || !it.isRead) return;
    if (toRow.isFolder && !hasTree) return flipTree();
    const row = [...own.current!.parentElement!.querySelectorAll<HTMLElement>(".nd")].find((one) => one.title === toRow.path);
    if (!row) return;
    it.toRow = null;
    const tree = row.closest<HTMLElement>(".fl")!;
    const [box, at] = [tree.getBoundingClientRect(), row.getBoundingClientRect()];
    if (toRow.isFolder || at.top < box.top || at.bottom > box.bottom) tree.scrollTop += ((at.top - box.top) * tree.offsetHeight) / box.height - tree.clientHeight / 3;
  });

  const { set } = changes;
  const changed = new Map(set?.root === it.root ? set?.files.map((one) => [one.path, one]) : []);
  const paths = [...changed.keys()];
  const markOf = (node: Node) => {
    if (node.kind === "folder") return node.isShut && paths.some((path) => path.startsWith(`${node.path}/`)) ? IN_IT : null;
    const status = changed.get(node.path)?.status;
    return status ? (status === "added" ? ADDED : CHANGED) : null;
  };
  const nodes = it.nodes;
  const telling = apart(it.tabs.map((one) => one.path));
  const tabs = it.tabs.map((one, n): TabOf => {
    const { path } = one;
    const isUnsaved = edits.isStuck(it.root, path);
    const [folder, name] = split(path);
    return {
      id: path, name, icon: <FileIcon path={path} size={15} />, ...(telling[n] ? { apart: telling[n] } : {}), where: folder.slice(0, -1),
      tip: `${spelled(isHeld(path) ? name : path)}${isUnsaved ? ", not saved" : ""}`, isOn: path === it.path, isLoose: !it.isKept(one), isUnsaved,
      pick: () => it.choose(path), keep: () => it.keep(path), close: () => it.close(path),
    };
  });
  return (
    <>
      <div ref={own} className="lh" style={{ position: "relative" }}>
        {nodes.length > 0 && !it.problem && (
          <>
            <button
              type="button" className={`ib sm ${hasTree ? "on" : ""}`} aria-label="File tree" title={hasTree ? "Hide the file tree" : "Show the file tree"} aria-pressed={hasTree}
              onClick={flipTree}
            ><Icon of="TREE" /></button>
            <Tabs label="Open files" all="All open files" tabs={tabs} />
          </>
        )}
      </div>
      {it.problem ? <p className="none">{spelled(it.problem.message)}{it.problem.hint ? ` ${spelled(it.problem.hint)}` : ""}</p>
      : nodes.length ? (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: isAbove ? "column" : "row", gap: 6, padding: "0 8px 8px" }}>
          {hasTree && <Tree isAbove={isAbove} nodes={nodes} chosen={it.path} choose={(path) => it.choose(path)} keep={(path) => it.keep(path)} fold={(folder) => void it.fold(folder)} markOf={markOf} isUnsaved={(node) => (node.kind === "folder" ? node.isShut && edits.hasStuck(it.root, node.path) : edits.isStuck(it.root, node.path))} />}
          <File at={at} host={host} opensFormatted={opensFormatted} change={it.path ? changed.get(it.path) : undefined} />
        </div>
      ) : it.isRead ? <p className="none">No files yet.</p> : null}
    </>
  );
}

function File({ at, host, opensFormatted, change }: {
  at: Conversation; host: Host; opensFormatted: boolean; change: Servo.ChangedFile | undefined;
}) {
  const { files, changes } = at;
  const { path, content, picked } = files;
  // A file stands until the next one is read, for the moment that takes.
  const last = useRef<{ path: string; content: typeof content } | null>(null);
  const isLight = useLight();
  const own = files.pictures;
  const pictures = useMemo(() => own && { isLight, of: (link: string) => own.of(link) }, [own, isLight]);
  const isThere = path !== null && !!content && files.contentPath === path;
  const edit = useStore(isThere && content.is === "text" ? content.edit : NONE);
  const [comparing, setComparing] = useState<Edit["theirs"]>(null);
  const compared = useMemo(() => (comparing && comparing === edit.theirs ? edit.compared() : null), [comparing, edit, edit.theirs]);
  if (path !== null && content && files.contentPath === path) last.current = { path, content };
  if (path === null) last.current = null;
  if (path === null) return <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)", display: "flex" }}><p className="none" style={{ padding: 20 }}>Choose a file.</p></div>;
  const shown = last.current?.content ?? null;
  const shownPath = last.current?.path ?? path;
  const [folder, name] = split(path);
  const canFormat = isMarkdown(path) && !isElsewhere(path);
  const text = shown?.is === "text" ? shown : null;
  const isDoc = canFormat && !!text?.edit.text && isMarkdown(shownPath) && !(files.asSource.get(path) ?? !opensFormatted);
  const whole = isElsewhere(path) ? path : `${files.root}/${path}`;
  // Servo takes only files in the folder that the session works in.
  const inside = whole.startsWith(`${at.cwd}/`) ? whole.slice(at.cwd.length + 1) : null;
  const marked = shownPath !== path ? undefined : change ? changes.newLinesOf(path) : NO_LINES;
  const bar = picked && text && (
    <PickedBar
      key={picked.a} at={at} canAttach={!!inside} of={excerptOf(Diff.whole(text.edit.text, null), picked, inside ?? path)}
      clear={() => files.pick(null)}
    />
  );
  return (
    <div className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 28, padding: "0 4px 0 8px", flex: "none" }}>
        <span className="cut" title={isHeld(path) ? name : path} style={{ direction: "rtl", textAlign: "left", fontWeight: 500 }}><bdi><span style={{ color: "var(--dim)", fontWeight: 400 }}>{spelled(folder)}</span>{spelled(name)}</bdi></span>
        {!!change?.counts?.added && <span style={{ color: "var(--ok)", fontVariantNumeric: "tabular-nums" }}>+{change.counts.added.toLocaleString()}</span>}
        {!!change?.counts?.removed && <span style={{ color: "var(--bad)", fontVariantNumeric: "tabular-nums" }}>−{change.counts.removed.toLocaleString()}</span>}
        <span style={{ flex: 1 }} />
        {canFormat && (
          <Segments label="Show the file as" className="pvw">
            {([["Formatted", "eye", isDoc], ["Source", "code", !isDoc]] as const).map(([name, icon, isOn]) => (
              <button key={name} type="button" className={`sg ${isOn ? "on" : ""}`} aria-label={name} title={name} aria-pressed={isOn} onClick={() => files.showAs(path, name === "Source")}>
                <Ui of={icon} size={14} stroke={1.4} />
              </button>
            ))}
          </Segments>
        )}
        {inside && (
          <button type="button" className="ib sm" aria-label="Attach this file" title="Attach this file" onClick={() => at.attach([{ path: inside }])}><Icon of="CLIP" /></button>
        )}
        {!isHeld(path) && <button type="button" className="ib sm" aria-label="Open in your editor" title="Open in your editor" onClick={() => host.edit(whole)}><Icon of="OUT" /></button>}
      </div>
      {isThere && edit.theirs && (
        <Meanwhile
          edit={edit} isComparing={!!compared} compare={() => setComparing(compared ? null : edit.theirs)} useTheirs={() => { files.useTheirs(); edit.toText(); }}
        />
      )}
      {isThere && edit.problem && !edit.theirs && (
        <div className="edn" role="alert">
          <p>This file is not saved. {spelled(edit.problem.message)}{edit.problem.hint ? ` ${spelled(edit.problem.hint)}` : ""}</p>
          <span style={{ flex: 1 }} />
          <button type="button" className="ch go edb" onClick={() => { void edit.save(); edit.toText(); }}>Try again</button>
        </div>
      )}
      {compared ? (
        <Lines diff={compared} columns={1} label={`How your text of ${shownPath} differs`} />
      ) : text && isDoc ? (
        <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)", position: "relative", overflow: "hidden" }}>
          <Scrolled key={shownPath} spot={files.spotOf(shownPath, true)}>
            <Pictures.Provider value={pictures}><Doc
              text={text.edit.text} picked={picked}
              pick={(next, isMore) => files.pick(next && {
                a: isMore && picked ? Math.min(picked.a, picked.b, next.a) : next.a,
                b: isMore && picked ? Math.max(picked.a, picked.b, next.b) : next.b,
                side: null,
                ...(next.words === undefined ? {} : { words: next.words }),
              })}
            >{bar}</Doc></Pictures.Provider>
          </Scrolled>
        </div>
      ) : text ? (
        <Editor
          key={shownPath} edit={text.edit} label={`The text of ${shownPath}`} marked={marked} hit={files.hit?.path === shownPath ? files.hit : null} typed={() => files.keep(shownPath)} spot={files.spotOf(shownPath, false)}
          bar={(from, to, clear) => <PickedBar key={`${from} ${to}`} at={at} canAttach={!!inside} of={text.edit.excerpt(from, to, inside ?? path)} clear={clear} />}
        />
      ) : shown?.is === "lines" ? (
        <Lines key={shownPath} diff={shown.diff} columns={1} label={`The text of ${shownPath}`} />
      ) : (
        <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)", display: "flex", overflow: "hidden" }}>
          {shown?.is === "picture" ? (
            <img src={shown.url} alt={spelled(shownPath.split("/").at(-1)!)} style={{ margin: "auto", maxWidth: "calc(100% - 32px)", maxHeight: "calc(100% - 32px)", objectFit: "contain" }} />
          ) : shown && <p className="none" style={{ padding: 20 }}>{shown.is === "words" ? shown.text : shown.is === "failed" ? spelled(shown.problem.message) : ""}</p>}
        </div>
      )}
    </div>
  );
}

/** A formatted file, as far down as it was left. */
const Scrolled = ({ spot, children }: { spot: Spot; children: ReactNode }) => (
  <div ref={useSpot(spot)} className="scroll md doc" style={{ position: "absolute", inset: 0, overflow: "auto", padding: "18px 14px 64px", boxSizing: "border-box" }}>{children}</div>
);

/** The file changed while the owner edited it, and they say which of the two stays. */
function Meanwhile({ edit, isComparing, compare, useTheirs }: { edit: Edit; isComparing: boolean; compare: () => void; useTheirs: () => void }) {
  const { text, isServo } = edit.theirs!;
  const isGone = text === null;
  return (
    <div className="edn" role="alert">
      <p>{isServo ? `Servo ${isGone ? "deleted" : "changed"} this file` : `This file ${isGone ? "was deleted" : "changed"}`} while you were editing it.{isComparing ? ` Lines with + are yours, and lines with − are ${isServo ? "Servo’s" : "from the file"}.` : ""}</p>
      <span style={{ flex: 1 }} />
      {!isGone && <button type="button" className="tx tink edb" aria-pressed={isComparing} onClick={compare}>{isComparing ? "Back to editing" : "Compare"}</button>}
      <button type="button" className="tx tink edb" onClick={useTheirs}>{isGone ? "Discard mine" : isServo ? "Use Servo’s" : "Use the new one"}</button>
      <button type="button" className="ch go edb" onClick={() => { void edit.keepMine(); edit.toText(); }}>Keep mine</button>
    </div>
  );
}
