import { useEffect, useMemo, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { shownOf } from "../model/changes";
import { spelled } from "../model/seen";
import { Problem } from "../model/server";
import { useStore } from "../model/store";
import { type Outcome, type Restored, type Undo, filesOf } from "../model/undo";
import { Icon } from "./icons";
import { Lines } from "./Lines";
import { Grow } from "./Parts";

/** The dialog that puts files back, while the conversation has one open. */
export function UndoDialog({ at }: { at: Conversation }) {
  const { undo } = useStore(at);
  return undo && <Dialog key={at.session} undo={undo} />;
}

function Dialog({ undo }: { undo: Undo }) {
  useStore(undo);
  const own = useRef<HTMLElement>(null);
  const { points, chosen, outcome } = undo;
  // Opening a session can take a moment, and most of the time it does not.
  const [isLate, setLate] = useState(false);
  useEffect(() => {
    const timer = setTimeout(() => setLate(true), 300);
    return () => clearTimeout(timer);
  }, []);
  const isShown = !!points || isLate;
  useEffect(() => {
    const before = document.activeElement as HTMLElement | null;
    if (isShown) own.current!.focus({ preventScroll: true });
    return () => before?.focus?.({ preventScroll: true });
  }, [isShown]);
  // The files of the point before stand until those of the new one are there, so that nothing jumps.
  const last = useRef<Outcome | Problem | null>(null);
  if (outcome) last.current = outcome;
  const shown = outcome ?? last.current;
  const files = shown && !(shown instanceof Problem) ? shown.files : [];
  const notes = shown instanceof Problem ? [shown.message] : (shown?.notes ?? []);
  const others = files.filter((it) => undo.others.has(it.path)).length;
  const canRestore = !!outcome && files.length > 0 && !undo.isRestoring;
  const at = points?.findIndex((it) => it.id === chosen?.id) ?? -1;
  if (!isShown) return null;
  const move = (event: React.KeyboardEvent) => {
    const by = event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    const next = by && points?.[at + by];
    if (!next) return;
    event.preventDefault();
    undo.choose(next);
    (event.currentTarget.children[at + by] as HTMLElement).focus({ preventScroll: true });
  };
  return (
    <>
      <button type="button" className="veil dimv" aria-label="Close" tabIndex={-1} onClick={() => undo.keep()} />
      <section
        ref={own} tabIndex={-1} className="setw" role="dialog" aria-modal aria-label="Undo"
        style={{
          position: "absolute", top: "50%", left: "50%", width: "min(620px,calc(100% - 40px))", maxHeight: "calc(100% - 60px)", transform: "translate(-50%,-50%)",
          borderRadius: 22, zIndex: 8, display: "flex", flexDirection: "column", boxSizing: "border-box", padding: 22, gap: 18, outline: "none",
        }}
      >
        <h2 style={{ margin: 0, fontSize: 18, lineHeight: "24px", fontWeight: 650 }}>Undo changes to files</h2>
        {!points?.length ? (
          <p style={{ margin: 0, lineHeight: "20px", color: "var(--dim)" }}>
            {points ? spelled(undo.empty.join(" ")) || "There is nothing to undo." : "Looking for what can be undone…"}
          </p>
        ) : (
          <>
            <div style={{ flex: "0 1 auto", minHeight: 74, display: "flex", flexDirection: "column" }}>
              <h3 className="ph" style={{ margin: "0 0 8px" }}>Go back to before</h3>
              <div role="radiogroup" aria-label="Go back to before" className="scroll" onKeyDown={move} style={{ display: "flex", flexDirection: "column", gap: 1, overflow: "auto", maxHeight: 230 }}>
                {points.map((it, n) => (
                  <button
                    key={it.id} type="button" className="row stp" role="radio" aria-checked={n === at} tabIndex={n === at ? 0 : -1} title={spelled(it.name)}
                    onClick={() => undo.choose(it)} style={n <= at ? { background: "var(--fill)" } : {}}
                    ref={n === at ? inView : undefined}
                  >
                    <span className={`rad ${n === at ? "on" : ""}`} /><span className="cut" style={{ flex: 1 }}>{spelled(it.name)}</span><span className="num">{it.at}</span>
                  </button>
                ))}
              </div>
            </div>
            <div style={{ flex: "0 1 auto", minHeight: 0, display: "flex", flexDirection: "column", overflow: "hidden" }}>
              <h3 className="ph" style={{ margin: "0 0 8px" }}>What changes</h3>
              <div className="scroll" style={{ overflow: "auto", display: "flex", flexDirection: "column", gap: 1 }}>
                {files.map((it) => <File key={it.path} it={it} undo={undo} />)}
                {others > 0 && (
                  <p style={{ margin: "4px 10px", fontSize: 12, lineHeight: "18px", color: "var(--need)" }}>
                    No command changed {others === 1 ? "one of these files" : `${others} of these files`}. You or another program did. Going back takes {others === 1 ? "it" : "them"} back too. Servo saves the files first, so you can undo this.
                  </p>
                )}
                {notes.map((it) => <p key={it} style={{ margin: "4px 10px", fontSize: 12, lineHeight: "18px", color: "var(--dim)" }}>{spelled(it)}</p>)}
              </div>
            </div>
          </>
        )}
        {undo.said && <p role="status" style={{ margin: 0, lineHeight: "20px", color: "var(--need)" }}>{spelled(undo.said)}</p>}
        <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
          <span style={{ flex: 1, fontSize: 12, lineHeight: "18px", color: "var(--dim)" }}>{!!points?.length && "The conversation stays, and Servo is told what you undid."}</span>
          <button type="button" className="ch lt" disabled={undo.isRestoring} onClick={() => undo.keep()}>{points?.length ? "Keep" : "Close"}</button>
          {!!points?.length && (
            <button type="button" className="ch go" disabled={!canRestore} onClick={() => void undo.restore()}>
              {undo.isRestoring ? "Restoring…" : files.length ? `Restore ${filesOf(files.length)}` : "Restore"}
            </button>
          )}
        </div>
      </section>
    </>
  );
}

/** Scrolls the list alone. `scrollIntoView` would move the window too, which hides what is beside it. */
function inView(row: HTMLElement | null) {
  const list = row?.parentElement;
  if (!row || !list) return;
  const above = row.getBoundingClientRect().top - list.getBoundingClientRect().top;
  if (above < 0) list.scrollTop += above;
  else list.scrollTop += Math.max(0, above + row.offsetHeight - list.clientHeight);
}

function File({ it, undo }: { it: Restored; undo: Undo }) {
  const isOpen = undo.open === it.path;
  const found = undo.diffOf(it.path);
  const shown = useMemo(() => found && !(found instanceof Problem) ? shownOf(found, it) : null, [found, it]);
  const { counts } = it;
  return (
    <div style={{ flex: "none" }}>
      <button type="button" className="row stp" aria-expanded={isOpen} title={it.path} onClick={() => undo.toggle(it.path)} style={{ width: "100%", boxSizing: "border-box" }}>
        <span className={`chev ${isOpen ? "on" : ""}`}><Icon of="CHEV" /></span>
        <span className="cut" style={{ flex: 1 }}>{spelled(it.path)}</span>
        {undo.others.has(it.path) && <span style={{ color: "var(--need)", fontSize: 12, flex: "none" }}>Not by a command</span>}
        <span style={{ color: it.status === "deleted" ? "var(--bad)" : "var(--dim)", fontSize: 12 }}>{spelled(it.note)}</span>
        <span className="num" style={{ width: 44, color: "var(--ok)" }}>{counts?.added ? `+${counts.added}` : ""}</span>
        <span className="num" style={{ width: 44, color: "var(--bad)" }}>{counts?.removed ? `−${counts.removed}` : ""}</span>
      </button>
      <Grow show={isOpen && !!found}>
        <div style={{ margin: "4px 0 8px" }}>
          {shown?.is === "lines" ? <Lines diff={shown.diff} columns={1} most={260} label={`The lines of ${it.path}`} />
          : <p style={{ margin: "0 10px", fontSize: 12, lineHeight: "18px", color: "var(--dim)" }}>{shown?.is === "words" ? shown.text : found instanceof Problem ? found.message : ""}</p>}
        </div>
      </Grow>
    </div>
  );
}
