import { useEffect, useMemo, useRef } from "react";
import type { Conversation } from "../model/conversation";
import { excerptOf } from "../model/diff";
import { isMarkdown } from "../model/files";
import type { Host } from "../model/host";
import { spelled } from "../model/seen";
import { useStore } from "../model/store";
import type { Node } from "../model/tree";
import { Icon, Ui } from "./icons";
import { Lines } from "./Lines";
import { PickedBar } from "./PickedBar";
import { useLight } from "./App";
import { Doc, Pictures } from "./Rich";
import { type Mark, Tree, useAbove, useTree } from "./Tree";

const CHANGED: Mark = { letter: "M", title: "Changed", color: "var(--need)" };
const ADDED: Mark = { letter: "A", title: "Added", color: "var(--ok)" };
const IN_IT: Mark = { letter: "•", title: "Changes in it", color: "var(--need)" };

/** The files of the folder that a session works in, which can be read here and not written. */
export function Files({ at, host, isOpen, opensFormatted }: { at: Conversation; host: Host; isOpen: boolean; opensFormatted: boolean }) {
  useStore(at);
  const it = useStore(at.files);
  const changes = useStore(at.changes);
  const canReadChanges = isOpen && !at.isNew && at.stage.is === "open";
  useEffect(() => (isOpen ? it.watch() : undefined), [it, isOpen, at.cwd]);
  // What changed is marked here too, once the session runs. Looking at files starts none.
  useEffect(() => (canReadChanges ? changes.watch() : undefined), [changes, canReadChanges]);
  const [own, isAbove] = useAbove();
  const [hasTree, flipTree] = useTree();

  const { set } = changes;
  const changed = new Map(set?.root === it.root ? set?.files.map((one) => [one.path, one.status]) : []);
  const paths = [...changed.keys()];
  const markOf = (node: Node) => {
    if (node.kind === "folder") return node.isShut && paths.some((path) => path.startsWith(`${node.path}/`)) ? IN_IT : null;
    const status = changed.get(node.path);
    return status ? (status === "added" ? ADDED : CHANGED) : null;
  };
  const nodes = it.nodes;
  return (
    <>
      <div ref={own} className="lh" style={{ position: "relative" }}>
        {nodes.length > 0 && !it.problem && (
          <>
            <button
              type="button" className={`ib sm ${hasTree ? "on" : ""}`} aria-label="File tree" title={hasTree ? "Hide the file tree" : "Show the file tree"} aria-pressed={hasTree}
              onClick={flipTree}
            ><Icon of="TREE" /></button>
            <span className="lhs" title={it.root ?? undefined}><span className="cut">{spelled(it.root?.split("/").at(-1) ?? "")}</span></span>
          </>
        )}
      </div>
      {it.problem ? <p className="none">{spelled(it.problem.message)}{it.problem.hint ? ` ${spelled(it.problem.hint)}` : ""}</p>
      : nodes.length ? (
        <div style={{ flex: 1, minHeight: 0, display: "flex", flexDirection: isAbove ? "column" : "row", gap: 6, padding: "0 8px 8px" }}>
          {hasTree && <Tree isAbove={isAbove} nodes={nodes} chosen={it.path} choose={(path) => it.choose(path)} fold={(folder) => void it.fold(folder)} markOf={markOf} />}
          <File at={at} host={host} hasTree={hasTree} opensFormatted={opensFormatted} status={it.path ? changed.get(it.path) : undefined} />
        </div>
      ) : it.isRead ? <p className="none">No files yet.</p> : null}
    </>
  );
}

function File({ at, host, hasTree, opensFormatted, status }: {
  at: Conversation; host: Host; hasTree: boolean; opensFormatted: boolean; status: string | undefined;
}) {
  const { files, changes } = at;
  const { path, content, picked } = files;
  // A file stands until the next one is read, for the moment that takes.
  const last = useRef<{ path: string; content: typeof content } | null>(null);
  const isLight = useLight();
  const own = files.pictures;
  const pictures = useMemo(() => own && { isLight, of: (link: string) => own.of(link) }, [own, isLight]);
  if (path !== null && content && files.contentPath === path) last.current = { path, content };
  if (path === null) return <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)", display: "flex" }}><p className="none" style={{ padding: 20 }}>Choose a file.</p></div>;
  const shown = last.current?.content ?? null;
  const shownPath = last.current?.path ?? path;
  const canFormat = isMarkdown(path);
  const isDoc = canFormat && isMarkdown(shownPath) && !(files.asSource.get(path) ?? !opensFormatted);
  const whole = `${files.root}/${path}`;
  // Servo takes only files in the folder that the session works in.
  const inside = whole.startsWith(`${at.cwd}/`) ? whole.slice(at.cwd.length + 1) : null;
  const text = shown?.is === "text" ? shown : null;
  const marked = status && shownPath === path ? changes.newLinesOf(path) : undefined;
  const bar = picked && text && (
    <PickedBar
      key={`${picked.a} ${isDoc}`} at={at} canAttach={!!inside} of={excerptOf(text.diff, picked, inside ?? path)}
      clear={() => files.pick(null)}
    />
  );
  return (
    <div className="codec" style={{ flex: 1, minWidth: 0, minHeight: 0, display: "flex", flexDirection: "column", gap: 6 }}>
      <div style={{ display: "flex", alignItems: "center", gap: 8, height: 28, padding: "0 4px 0 8px", flex: "none" }}>
        <span className="cut" title={path} style={{ direction: "rtl", textAlign: "left", fontWeight: 500 }}><bdi>{spelled(hasTree ? path.split("/").at(-1)! : path)}</bdi></span>
        <span style={{ flex: 1 }} />
        {canFormat && (
          <span className="well pvw" role="group" aria-label="Show the file as">
            {([["Formatted", "eye", isDoc], ["Source", "code", !isDoc]] as const).map(([name, icon, isOn]) => (
              <button key={name} type="button" className={`sg ${isOn ? "on" : ""}`} aria-label={name} title={name} aria-pressed={isOn} onClick={() => files.showAs(path, name === "Source")}>
                <Ui of={icon} size={14} stroke={1.4} />
              </button>
            ))}
          </span>
        )}
        {inside && (
          <button type="button" className="ib sm" aria-label="Attach this file" title="Attach this file" onClick={() => at.attach([{ path: inside }])}><Icon of="CLIP" /></button>
        )}
        <button type="button" className="ib sm" aria-label="Open in your editor" title="Open in your editor" onClick={() => host.edit(whole)}><Icon of="OUT" /></button>
      </div>
      {text && isDoc ? (
        <div className="paper" style={{ flex: 1, minHeight: 0, borderRadius: "var(--inner)", position: "relative", overflow: "hidden" }}>
          <div key={shownPath} className="scroll md doc" style={{ position: "absolute", inset: 0, overflow: "auto", padding: "18px 14px 64px", boxSizing: "border-box" }}>
            <Pictures.Provider value={pictures}><Doc
              text={text.text} picked={picked}
              pick={(next, isMore) => files.pick(next && {
                a: isMore && picked ? Math.min(picked.a, picked.b, next.a) : next.a,
                b: isMore && picked ? Math.max(picked.a, picked.b, next.b) : next.b,
                side: null,
                ...(next.words === undefined ? {} : { words: next.words }),
              })}
            >{bar}</Doc></Pictures.Provider>
          </div>
        </div>
      ) : text ? (
        <Lines key={shownPath} diff={text.diff} columns={1} label={`The lines of ${shownPath}`} picked={picked} pick={(next) => files.pick(next)} marked={marked}>
          {bar}
        </Lines>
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
