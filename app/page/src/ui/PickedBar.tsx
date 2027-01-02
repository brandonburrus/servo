import type * as Servo from "servo-protocol";
import { type ReactNode, useLayoutEffect, useRef, useState } from "react";
import type { Conversation } from "../model/conversation";
import { Icon } from "./icons";

/** The height of the bar with the space around it. */
const ROOM = 46;

/**
 * Places `children` right by what was picked, which goes from `top` to `bottom` of what scrolls: under it, or over it where
 * there is no room below. It scrolls along, and stays in view for as long as enough of a long selection does.
 */
export function Beside({ top, bottom, left = 0, isHidden = false, children }: { top: number; bottom: number; left?: number | string; isHidden?: boolean; children: ReactNode }) {
  const own = useRef<HTMLDivElement>(null);
  const [isOver, setOver] = useState(false);
  useLayoutEffect(() => {
    let box = own.current!.parentElement;
    while (box && !/auto|scroll/.test(getComputedStyle(box).overflowY)) box = box.parentElement;
    if (!box) return;
    const from = box.scrollTop;
    // It keeps its side while the owner scrolls.
    setOver(bottom + ROOM > from + box.clientHeight && top - ROOM >= from);
  }, [top, bottom]);
  // Never over the first or last lines, where a short selection has nothing else.
  const inner = Math.min(ROOM, bottom - top);
  const [from, to] = isOver ? [top - ROOM, bottom - inner] : [top + inner, bottom + ROOM];
  return (
    <div ref={own} className={`beside-pick ${isOver ? "over" : ""}`} style={{ top: from, height: Math.max(to - from, ROOM), left, visibility: isHidden ? "hidden" : undefined }} onMouseDown={(event) => event.stopPropagation()}>
      {children}
    </div>
  );
}

/** What can be done with lines that the owner picked, in the changes or in a file. */
export function PickedBar({ at, of, name = of?.name, canAttach, clear, hint = "What should change here?", attach: attaches }: {
  at: Conversation; of: { excerpt: Servo.Excerpt; name: string } | null; name?: string | undefined; canAttach: boolean; clear: () => void; hint?: string;
  /** Attaches what is no part of a file. */
  attach?: (note?: string) => void;
}) {
  const [note, setNote] = useState<string | null>(null);
  const attach = (words?: string) => {
    if (!canAttach) return;
    if (attaches) attaches(words);
    else if (of) at.attachLines({ excerpt: of.excerpt, ...(words ? { note: words } : {}) });
    else return;
    clear();
  };
  return (
    <div className="glass selbar in">
      <span className="stx">{name}</span>
      {canAttach && note === null && (
        <>
          <button type="button" className="ch go" onClick={() => attach()} style={{ display: "flex", alignItems: "center", gap: 6 }}><Icon of="CLIP" />Attach as context</button>
          <button type="button" className="tx tink" aria-label="Comment" title="Comment" onClick={() => setNote("")}><Icon of="NOTE" /><span className="stl">Comment</span></button>
        </>
      )}
      {note !== null && (
        <>
          <input
            type="text" aria-label="Comment" placeholder={hint} value={note} autoFocus style={{ flex: "0 1 210px", minWidth: 0, paddingLeft: 10, fontSize: 13 }}
            onChange={(event) => setNote(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && note.trim() && !event.nativeEvent.isComposing) attach(note.trim());
              if (event.key !== "Escape") return;
              event.preventDefault();
              setNote(null);
            }}
          />
          <button type="button" className="ch go" disabled={!note.trim()} onClick={() => attach(note.trim())}>Add</button>
        </>
      )}
      <button type="button" className="ib sm" data-clear aria-label="Clear the selection" title="Clear the selection" onClick={clear}><Icon of="X" /></button>
    </div>
  );
}
