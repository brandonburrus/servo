import type * as Servo from "servo-protocol";
import { type ReactNode, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import type { Desk } from "../model/desk";
import { hint } from "../model/keys";
import { Diff, excerptOf } from "../model/diff";
import { NONE, type Edit } from "../model/edits";
import { type Spot, apart, isElsewhere, isHeld, isMarkdown, leadOf, titleAt } from "../model/files";
import type { Host } from "../model/host";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import type { Node } from "../model/tree";
import { useBelow } from "./below";
import { ComingText } from "./Coming";
import { Icon, Ui } from "./icons";
import { FileIcon } from "./FileIcon";
import { FileView, TextView, formOf } from "./FileView";
import { PictureAt } from "./PictureView";
import type { FindInFile } from "../model/find-in-file";
import { told } from "../model/words";
import { FindInText, bringUp, useSought } from "./FindInFile";
import { foldOver, lightUp, rangesIn, reveal } from "./found";
import { useMenuKeys } from "./RowMenu";
import { type TabOf, Tabs } from "./Tabs";
import { useSpot } from "./spot";
import { Editor } from "./Editor";
import { Lines } from "./Lines";
import { PickedBar } from "./PickedBar";
import { useLight } from "./light";
import { Doc, Inward, Pictures } from "./Rich";
import { ComingFiles, IN_IT, type Mark, Tree, layAt, useSide, useTree } from "./Tree";
import { Segments } from "./Segments";

const CHANGED: Mark = { letter: "M", title: "Changed", color: "var(--need)" };
const ADDED: Mark = { letter: "A", title: "Added", color: "var(--ok)" };
/** The folders of a file, up to the last slash, and its name. */
const split = (path: string): [folder: string, name: string] => [isHeld(path) ? "" : path.slice(0, path.lastIndexOf("/") + 1), path.slice(path.lastIndexOf("/") + 1)];
const NO_LINES: ReadonlySet<number> = new Set();

/** The files of the folder that a session works in, which can be read and edited here. */
export function Files({ at, desk, host, isOpen, opensFormatted, showsIgnored, showIgnored }: {
  at: Conversation; desk: Desk; host: Host; isOpen: boolean; opensFormatted: boolean;
  /** Whether what Git ignores is listed too, in all projects. */
  showsIgnored: boolean; showIgnored: (is: boolean) => void;
}) {
  useStore(at);
  const it = useStore(at.files);
  const edits = useStore(it.edits);
  const changes = useStore(at.changes);
  const canReadChanges = isOpen && at.hasFolder && (at.isNew || at.stage.is === "open");
  useEffect(() => (isOpen ? it.watch() : undefined), [it, isOpen, at.cwd]);
  // What changed is marked here too, once the session runs. Looking at files starts none.
  useEffect(() => (canReadChanges ? changes.watch() : undefined), [changes, canReadChanges]);
  const { saves } = edits;
  useEffect(() => {
    // Reading them takes a while in a large repository.
    const timer = saves ? setTimeout(() => changes.touch(), 1500) : undefined;
    return () => clearTimeout(timer);
  }, [changes, saves]);
  const [own, side] = useSide();
  const isAbove = side === "above";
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
  const [hasMenu, setMenu] = useState(false);
  const more = useRef<HTMLButtonElement>(null);
  const { content } = it;
  const canFind = it.path !== null && (content?.is === "text" || content?.is === "lines");
  const { now: place } = useStore(at.branches);
  const repository = !!place?.repository;
  // Without a repository Git ignores nothing, and there is nothing to switch.
  const withIgnored = showsIgnored || (!!place && !repository);
  const nodes = it.nodes(withIgnored);
  const flipIgnored = (is: boolean) => {
    showIgnored(is);
    it.search.look(it.search.text, is);
  };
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
      <div ref={own} className={`lh ${side === "right" ? "trR" : ""}`} style={{ position: "relative" }}>
        {nodes.length > 0 && !it.problem && (
          <>
            <button
              type="button" className={`ib sm ${hasTree ? "on" : ""}`} aria-label="File tree" title={hasTree ? "Hide the file tree" : "Show the file tree"} aria-pressed={hasTree}
              onClick={flipTree}
            ><Icon of="TREE" /></button>
            <Tabs label="Open files" all="All open files" tabs={tabs} end={(canFind || repository) && (
              <button ref={more} type="button" className={`ib sm fmo ${hasMenu ? "on" : ""}`} aria-label="More" title="More" aria-expanded={hasMenu} onClick={() => setMenu(!hasMenu)}><Icon of="MORE" /></button>
            )} />
          </>
        )}
      </div>
      {hasMenu && (
        <More
          button={() => more.current} close={() => setMenu(false)} find={canFind ? () => at.inFile.open() : null}
          ignored={repository ? { isOn: showsIgnored, flip: () => flipIgnored(!showsIgnored) } : null}
        />
      )}
      {it.problem ? <p className="none">{spelled(told(it.problem))}</p>
      : nodes.length || it.path !== null ? (
        <div style={layAt(side)}>
          {hasTree && nodes.length > 0 && <Tree
            isAbove={isAbove} nodes={nodes} chosen={it.path}
            attach={(path) => {
              const inside = at.pathIn(`${it.root}/${path}`);
              return inside ? () => at.attach([{ path: inside }]) : null;
            }}
            edit={(path) => (host.isAway ? null : () => host.edit(`${it.root}/${path}`))}
            choose={(path) => it.choose(path)} keep={(path) => it.keep(path)} fold={(folder) => void it.fold(folder)} markOf={markOf} isUnsaved={(node) => (node.kind === "folder" ? node.isShut && edits.hasStuck(it.root, node.path) : edits.isStuck(it.root, node.path))}
            search={{ of: it.search, withIgnored, ...(repository && !showsIgnored ? { showIgnored: () => flipIgnored(true) } : {}) }}
          />}
          <File at={at} desk={desk} host={host} opensFormatted={opensFormatted} change={it.path ? changed.get(it.path) : undefined} />
        </div>
      ) : it.isRead ? <p className="none">No files yet.</p> : <ComingFiles label="Reading the files" side={side} hasTree={hasTree} />}
    </>
  );
}

/** What a view of files offers beside them, here and for a pull request. */
export function More({ find, ignored = null, close, button }: { button: () => Element | null; find: (() => void) | null; ignored?: { isOn: boolean; flip: () => void } | null; close: () => void }) {
  const keys = useMenuKeys<HTMLDivElement>(true);
  useBelow(true, button, keys.ref);
  return (
    <>
      <button type="button" className="veil" aria-label="Close" tabIndex={-1} style={{ position: "fixed", zIndex: 4 }} onClick={close} />
      <div
        {...keys} className="glass pop tr on" role="menu" aria-label="More"
        style={{ position: "absolute", top: 0, left: 0, width: 226, boxSizing: "border-box", borderRadius: 16, padding: 6, zIndex: 5, outline: "none" }}
      >
        {find && (
          <button type="button" className="opt" role="menuitem" onClick={() => { close(); find(); }}>
            <span style={{ display: "flex", justifyContent: "center", width: 15, flex: "none", color: "var(--dim)" }}><Icon of="FIND" /></span>
            <span className="cut" style={{ flex: 1, textAlign: "left" }}>Find in this file</span>
            <span className="v" aria-hidden>{hint("find")}</span>
          </button>
        )}
        {ignored && (
          <button type="button" className="opt" role="menuitemcheckbox" aria-checked={ignored.isOn} onClick={() => { close(); ignored.flip(); }}>
            <Ui of="eye" size={15} stroke={1.4} color="var(--dim)" />
            <span className="cut" style={{ flex: 1, textAlign: "left" }}>Show gitignored files</span>
            {ignored.isOn && <Icon of="TICK" />}
          </button>
        )}
      </div>
    </>
  );
}

function File({ at, desk, host, opensFormatted, change }: {
  at: Conversation; desk: Desk; host: Host; opensFormatted: boolean; change: Servo.ChangedFile | undefined;
}) {
  const { files, changes } = at;
  const { path, content, picked } = files;
  // A file stands until the next one is read, for the moment that takes.
  const last = useRef<{ path: string; content: NonNullable<typeof content> } | null>(null);
  const isLight = useLight();
  const own = files.pictures;
  const pictures = useMemo(() => own && { isLight, of: (link: string) => own.of(link) }, [own, isLight]);
  const inward = useCallback((link: string) => {
    const from = files.contentPath;
    const to = from === null ? null : leadOf(from, link);
    return to && (() => void files.follow(from!, to));
  }, [files, files.contentPath]);
  const isThere = path !== null && !!content && files.contentPath === path;
  const edit = useStore(isThere && content.is === "text" ? content.edit : NONE);
  const [comparing, setComparing] = useState<Edit["theirs"]>(null);
  const compared = useMemo(() => (comparing && comparing === edit.theirs ? edit.compared() : null), [comparing, edit, edit.theirs]);
  if (path !== null && content && files.contentPath === path) last.current = { path, content };
  const seen = last.current;
  const words = seen?.content.is === "text" ? seen.content.edit.text : seen?.content.is === "lines" ? seen.content.text ?? null : null;
  const form = useMemo(() => (words === null || !seen ? null : formOf(seen.path, words)), [words, seen?.path]);
  if (path === null) last.current = null;
  if (path === null) return <div className="paper" style={{ flex: 1, minHeight: 0, display: "flex" }}><p className="none" style={{ padding: 20 }}>Choose a file.</p></div>;
  const shown = last.current?.content ?? null;
  const shownPath = last.current?.path ?? path;
  const [folder, name] = split(path);
  const text = shown?.is === "text" ? shown : null;
  const canFormat = form !== null || (isMarkdown(shownPath) && !isElsewhere(shownPath));
  // Values stay hidden until somebody asks for them.
  const isFormatted = canFormat && !(files.asSource.get(shownPath) ?? (!opensFormatted && !(form?.is === "code" && form.kind === "secret")));
  const isDoc = isFormatted && !!text?.edit.text && isMarkdown(shownPath);
  const hasView = isFormatted && form !== null;
  const show = host.isAway || isHeld(path) ? null : () => host.reveal(isElsewhere(path) ? path : `${files.root}/${path}`);
  const inside = at.pathIn(isElsewhere(path) ? path : `${files.root}/${path}`);
  const marked = shownPath !== path ? undefined : change ? changes.newLinesOf(path) : NO_LINES;
  const bar = picked && text && (
    <PickedBar
      key={picked.a} at={at} canAttach={!!inside} of={excerptOf(Diff.whole(text.edit.text, null), picked, inside ?? path)}
      clear={() => files.pick(null)}
    />
  );
  return (
    <div className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column" }}>
      <div className="fhead">
        <span className="cut" title={isHeld(path) ? name : path}><bdi><span style={{ color: "var(--dim)", fontWeight: 400 }}>{spelled(folder)}</span>{spelled(name)}</bdi></span>
        {!!change?.counts?.added && <span style={{ color: "var(--ok)", fontVariantNumeric: "tabular-nums" }}>+{change.counts.added.toLocaleString()}</span>}
        {!!change?.counts?.removed && <span style={{ color: "var(--bad)", fontVariantNumeric: "tabular-nums" }}>−{change.counts.removed.toLocaleString()}</span>}
        <span style={{ flex: 1 }} />
        {canFormat && (
          <Segments label="Show the file as" className="pvw">
            {([["Formatted", "eye", isFormatted], ["Source", "code", !isFormatted]] as const).map(([name, icon, isOn]) => (
              <button key={name} type="button" className={`sg ${isOn ? "on" : ""}`} aria-label={name} title={name} aria-pressed={isOn} onClick={() => files.showAs(shownPath, name === "Source")}>
                <Ui of={icon} size={14} stroke={1.4} />
              </button>
            ))}
          </Segments>
        )}
      </div>
      {isThere && edit.theirs && (
        <Meanwhile
          edit={edit} isComparing={!!compared} compare={() => setComparing(compared ? null : edit.theirs)} useTheirs={() => { files.useTheirs(); edit.toText(); }}
        />
      )}
      {isThere && edit.problem && !edit.theirs && (
        <div className="edn" role="alert">
          <p>This file is not saved. {spelled(told(edit.problem))}</p>
          <span style={{ flex: 1 }} />
          <button type="button" className="ch go edb" onClick={() => { void edit.save(); edit.toText(); }}>Try again</button>
        </div>
      )}
      {(!hasView || form.is === "code" || form.is === "notebook") && !compared && (text || shown?.is === "lines") && <FindInText find={at.inFile} done={text && !isDoc ? () => text.edit.toText() : undefined} />}
      {compared ? (
        <Lines diff={compared} columns={1} label={`How your text of ${shownPath} differs`} />
      ) : hasView && words !== null ? (
        <TextView
          key={shownPath} form={form} text={words} path={shownPath} at={at} desk={desk} spot={files.spotOf(shownPath, true)}
          scrolled={(children) => (
            <div className="paper" style={{ flex: 1, minHeight: 0, position: "relative", overflow: "hidden" }}>
              <Scrolled className={`vwco ${form.is === "code" ? `k-${form.kind}` : ""}`} spot={files.spotOf(shownPath, true)} find={at.inFile} text={words}>{children}</Scrolled>
            </div>
          )}
        />
      ) : shown?.is === "bytes" ? (
        <FileView key={`${shown.kind} ${shownPath}`} is={shown.kind} bytes={shown.bytes} path={shownPath} at={at} spot={files.spotOf(shownPath, true)} show={show} hasLog={files.hasLog(shownPath)} />
      ) : shown?.is === "picture" ? <PictureAt key={shown.url} url={shown.url} name={spelled(shownPath.split("/").at(-1)!)} path={shownPath} />
      : text && isDoc ? (
        <div className="paper" style={{ flex: 1, minHeight: 0, position: "relative", overflow: "hidden" }}>
          <Scrolled key={shownPath} spot={files.spotOf(shownPath, true)} find={at.inFile} text={text.edit.text} part={files.toPart?.path === shownPath ? files.toPart : null} isAtPart={() => (files.toPart = null)}>
            <Inward.Provider value={inward}><Pictures.Provider value={pictures}><Doc
              text={text.edit.text} picked={picked}
              pick={(next, isMore) => files.pick(next && {
                a: isMore && picked ? Math.min(picked.a, picked.b, next.a) : next.a,
                b: isMore && picked ? Math.max(picked.a, picked.b, next.b) : next.b,
                side: null,
                ...(next.words === undefined ? {} : { words: next.words }),
              })}
            >{bar}</Doc></Pictures.Provider></Inward.Provider>
          </Scrolled>
        </div>
      ) : text ? (
        <Editor
          key={shownPath} edit={text.edit} label={`The text of ${shownPath}`} marked={marked} hit={files.hit?.path === shownPath ? files.hit : null} typed={() => files.keep(shownPath)} spot={files.spotOf(shownPath, false)} find={at.inFile}
          bar={(from, to, clear) => <PickedBar key={`${from} ${to}`} at={at} canAttach={!!inside} of={text.edit.excerpt(from, to, inside ?? path)} clear={clear} />}
        />
      ) : shown?.is === "lines" ? (
        <Lines key={shownPath} diff={shown.diff} columns={1} find={at.inFile} label={`The text of ${shownPath}`} />
      ) : (
        <div className="paper" style={{ flex: 1, minHeight: 0, display: "flex", overflow: "hidden" }}>
          {!shown ? <ComingText isCode label="Reading the file" /> : <p className="none" style={{ padding: 20 }}>{shown.is === "words" ? shown.text : shown.is === "failed" ? spelled(shown.problem.message) : ""}</p>}
        </div>
      )}
    </div>
  );
}

/** A formatted file, as far down as it was left. */
function Scrolled({ spot, find, text, className = "md doc", part = null, isAtPart, children }: {
  className?: string; spot: Spot; find: FindInFile; text: string; children: ReactNode;
  /** The title that a link led to, and what to do once it is in view. */
  part?: { part: string } | null; isAtPart?: () => void;
}) {
  const box = useSpot(spot);
  const { isOpen } = useStore(find);
  const down = () => {
    const it = box.current!;
    return { top: it.getBoundingClientRect().top, scale: it.getBoundingClientRect().height / it.offsetHeight || 1 };
  };
  useSought<Range>(find, box, text, {
    all: (pattern) => rangesIn(box.current!, pattern),
    at: (it) => ((foldOver(it, box.current!) ?? it).getBoundingClientRect().top - down().top) / down().scale + box.current!.scrollTop,
    top: () => box.current!.scrollTop,
    mark: (all, now) => lightUp(all, all[now] ?? null, "file-"),
    show: (it) => {
      for (let fold; (fold = foldOver(it, box.current!)); ) fold.open = true;
      reveal(it, box.current!);
      bringUp(it.getBoundingClientRect(), box.current!);
    },
  });
  useLayoutEffect(() => {
    if (!part) return;
    const titles = [...box.current!.querySelectorAll<HTMLElement>("[role=heading]:not([data-loose])")];
    const at = titleAt(titles.map((it) => it.textContent ?? ""), part.part);
    if (at >= 0) box.current!.scrollTop += (titles[at]!.getBoundingClientRect().top - down().top) / down().scale - 14;
    isAtPart?.();
  }, [part]);
  return <div ref={box} data-sought className={`scroll ${className} ${isOpen ? "fnr" : ""}`} style={{ position: "absolute", inset: 0, overflow: "auto", padding: "18px 14px 64px", boxSizing: "border-box" }}>{children}</div>;
}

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
